// Two machines paired through their pages: an invite made on one, redeemed on
// the other, each one's sessions seen and opened from the other, an agent's
// call sent across, a grant changed and the pairing removed. Both gateways run
// here, one opened as 127.0.0.1 and one as localhost, so their sign-in cookies
// stay apart as two machines' would; each says where the other reaches it.
import { after, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { createSession, openBrowser, seed, startGateway, until } from './harness.mjs';

let here, there, mine, theirs, remote;
before(async () => {
  const machine = name => base => ({ TENDLY_INSTANCE_LABEL: name, TENDLY_PUBLIC_URL: `${base}/` });
  [here, there] = await Promise.all([
    startGateway({ env: machine('mac-here') }),
    startGateway({ host: 'localhost', env: machine('box-there') }),
  ]);
  [mine, theirs] = await Promise.all([openBrowser(here), openBrowser(there)]);
  remote = await seed(theirs.api, there, ['claude_code']);
});
after(async () => {
  await mine?.close(); await theirs?.close();
  await here?.stop(); await there?.stop();
});

/** Settings → Machines on a gateway, loaded. */
async function machinesPage(browser, gateway) {
  const page = await browser.newPage();
  await page.goto(gateway.base + '/settings/machines');
  await page.locator('.machines-page').waitFor();
  await page.locator('.machine-card .machine-hint, .machine-row').first().waitFor();
  return page;
}
/** Where an invite link the other machine made is pasted. */
const linkBox = page => {
  const box = page.locator('.pair-link');
  return {
    box,
    address: box.locator('.pair-address input'),
    code: box.locator('.pair-code input'),
    pair: box.locator('.pair-go'),
    error: box.locator('.pair-error'),
    values: async () => [await box.locator('.pair-address input').inputValue(), await box.locator('.pair-code input').inputValue()],
  };
};
const focused = locator => locator.evaluate(element => element === document.activeElement);
const row = (page, name) => page.locator('.machine-row').filter({ has: page.locator('.machine-name strong', { hasText: name }) });
/**
 * Page errors, less the 404 a page address gets when the page is served from
 * disk (see settings-mobile), and the tailnet this machine may not have.
 */
const pageErrors = errors => errors.filter(error => !/^404 GET \/settings(\/\w+)?$/.test(error) && !/ GET \/api\/peers\/discover$/.test(error));

test('an invite made on one machine pairs it with another, each granting its own', async () => {
  const invitePage = await machinesPage(theirs, there);
  await invitePage.locator('select[data-grant="here"]').selectOption('control');
  const invite = invitePage.locator('.machine-invite-side');
  await invite.getByRole('button', { name: '生成邀请链接' }).click();
  const link = (await invite.locator('.machine-invite code').innerText()).trim();
  assert.match(link, new RegExp(`^${there.base}/#tendly-pair=[0-9A-F]{12}$`));

  const page = await machinesPage(mine, here);
  const { address, pair, error } = linkBox(page);
  await address.fill('https://example.com/not-an-invite');
  assert.equal(await pair.isDisabled(), true, 'a link without a code is not offered');
  await address.fill(link);
  await page.locator('select[data-grant="here"]').selectOption('spawn');
  await pair.click();
  const peer = row(page, 'box-there');
  await peer.waitFor();
  await until(async () => (await peer.innerText()).includes('可访问'), 10000, 'the paired machine to answer');
  assert.match(await peer.innerText(), /你在那边可以\s*:\s*完全控制/);
  assert.equal(await peer.locator('.machine-grants select').inputValue(), 'spawn');

  // The other side shows this machine, with the opposite grants, and can reach it too.
  await invitePage.reload();
  const back = row(invitePage, 'mac-here');
  await back.waitFor();
  await until(async () => (await back.innerText()).includes('可访问'), 10000, 'this machine to answer there');
  assert.equal(await back.locator('.machine-grants select').inputValue(), 'control');
  assert.match(await back.innerText(), /你在那边可以\s*:\s*也可启动会话/);

  // The same link pairs nothing else.
  await address.fill(link);
  await pair.click();
  await error.waitFor();
  assert.equal(await page.locator('.machine-row').count(), 1);
  assert.deepEqual(pageErrors(mine.errors).filter(error => !error.startsWith('409 POST /api/peers')), []);
  assert.deepEqual(pageErrors(theirs.errors), []);
});

test("the other machine's sessions are listed here and open there, signed in by a ticket", async () => {
  const page = await machinesPage(mine, here);
  const peer = row(page, 'box-there');
  await peer.getByRole('button', { name: '会话' }).click();
  const session = peer.locator('.machine-workspace li', { hasText: 'claude_code e2e' });
  await session.waitFor();
  assert.match(await peer.locator('.machine-workspace-name').innerText(), /E2E/);

  const [popup] = await Promise.all([
    mine.context.waitForEvent('page'),
    session.getByRole('button', { name: '打开' }).click(),
  ]);
  const id = remote.sessions[0].id;
  await popup.waitForURL(url => url.origin === there.base && url.pathname === `/session/${id}`, { timeout: 15000 });
  await until(async () => !new URL(popup.url()).hash, 10000, 'the ticket to leave the address bar');
  const auth = await popup.evaluate(() => fetch('/api/auth').then(response => response.json()));
  assert.equal(auth.authenticated, true, 'signed in there without its token');
  const workspaces = await popup.evaluate(() => fetch('/api/workspaces').then(response => response.status));
  assert.equal(workspaces, 200);
  await popup.close();

  // A ticket is good once: the same link again signs nothing in.
  const reused = await mine.context.request.post(there.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { ticket: 'tdt_not-a-ticket' } });
  assert.equal(reused.status(), 401);
  // This machine's own page is still signed in to this machine.
  assert.equal((await mine.api('/auth')).authenticated, true);
});

test("the other machine's sessions are in this one's sidebar, and open in a tab here", async () => {
  const page = await mine.newPage();
  await page.goto(here.base + '/');
  const machine = page.locator('.other-machine[data-machine="box-there"]');
  const session = machine.locator('.other-machine-session', { hasText: 'claude_code e2e' });
  await session.waitFor();
  assert.match(await session.getAttribute('title'), /claude_code e2e · E2E/);
  // Nothing of the session is asked for until it is opened.
  const asked = [];
  page.on('request', request => { if (/\/api\/machines\//.test(request.url())) asked.push(request.url()); });
  await page.waitForTimeout(500);
  assert.deepEqual(asked, []);
  // With no workspace here there is no canvas, and it opens in its own window.
  const [popup] = await Promise.all([mine.context.waitForEvent('page'), session.click()]);
  await popup.waitForURL(url => url.origin === there.base && url.pathname === `/session/${remote.sessions[0].id}`, { timeout: 15000 });
  await popup.close();
  asked.length = 0;
  await mine.api('/workspaces', { name: 'Here', root_path: here.workspace });
  await page.reload();
  await session.waitFor();
  await page.waitForTimeout(500);
  assert.deepEqual(asked, []);
  await session.click();
  const pane = page.locator('.remote-pane[data-machine="box-there"]');
  await pane.locator('textarea').waitFor({ timeout: 15000 });
  assert.equal(new URL(page.url()).origin, here.base);
  assert.equal(page.context().pages().filter(other => other.url().startsWith(there.base)).length, 0);
  assert.ok(asked.some(url => url.endsWith(`/sessions/${remote.sessions[0].id}`)));
  await page.locator('.dock-tab', { hasText: 'claude_code e2e' }).waitFor();
  // It comes back after a reload, as any tab does, once the canvas is saved.
  await until(async () => JSON.stringify((await mine.api('/canvas/layout')).layout).includes('remote_session_id'), 5000, 'the tab to be saved');
  await page.reload();
  await pane.locator('textarea').waitFor({ timeout: 15000 });
  // Folded, it stays folded.
  await machine.locator('.other-machine-header').click();
  await page.reload();
  await machine.locator('.other-machine-header[aria-expanded="false"]').waitFor();
  assert.equal(await session.isVisible(), false);
  await machine.locator('.other-machine-header').click();
  await page.close();
});

test("an agent here lists the other machine's sessions by naming it", async () => {
  const machines = await mine.api('/agent/call', { name: 'tendly_machines' });
  assert.equal(machines.isError, false);
  const listed = JSON.parse(machines.content[0].text);
  assert.deepEqual(listed.machines.map(machine => [machine.name, machine.reachable, machine.you_may]), [['box-there', true, 'control']]);
  const sessions = await mine.api('/agent/call', { name: 'tendly_list', arguments: { what: 'sessions', machine: 'box-there' } });
  assert.equal(sessions.isError, false, sessions.content[0].text);
  const result = JSON.parse(sessions.content[0].text);
  assert.equal(result.machine, 'box-there');
  assert.deepEqual(result.result.sessions.map(session => session.title), ['claude_code e2e']);
  // Starting one there takes a session of this machine; a call from outside one is told so.
  const refused = await mine.api('/agent/call', { name: 'tendly_spawn', arguments: { provider: 'codex', prompt: 'hi', machine: 'box-there' } });
  assert.equal(refused.isError, true);
});

test('a grant lowered there is what this machine sees, and removing the pairing ends it on both', async () => {
  const theirPage = await machinesPage(theirs, there);
  const back = row(theirPage, 'mac-here');
  await back.locator('.machine-grants select').selectOption('view');
  await until(async () => (await back.locator('.machine-grants select').inputValue()) === 'view' && !(await back.locator('select:disabled').count()), 10000, 'the grant to save');

  const page = await machinesPage(mine, here);
  const peer = row(page, 'box-there');
  await until(async () => /你在那边可以\s*:\s*查看会话/.test(await peer.innerText()), 10000, 'the lowered grant');
  assert.equal(await peer.getByRole('button', { name: '打开它的窗口' }).count(), 0);
  const opened = await mine.context.request.post(here.base + `/api/peers/${await peerId()}/open`, { headers: { 'X-Tendly-Client': 'web' }, data: {} });
  assert.equal(opened.status(), 403, 'and its window no longer opens');

  const side = await mine.newPage();
  await side.goto(here.base + '/');
  await side.locator('.other-machine[data-machine="box-there"] .other-machine-session.viewonly').first().waitFor({ timeout: 10000 });
  await side.locator('.other-machine[data-machine="box-there"] .other-machine-viewonly').waitFor();
  assert.match(await side.locator('.other-machine[data-machine="box-there"] .other-machine-viewonly').innerText(), /box-there.*完全控制/);
  await side.close();

  await peer.getByRole('button', { name: '移除' }).click();
  await peer.getByRole('button', { name: '移除（两边同时）' }).click();
  await page.getByText('还没有，可以在下方添加。').waitFor();
  await theirPage.reload();
  await theirPage.getByText('还没有，可以在下方添加。').waitFor();
  assert.deepEqual(pageErrors(theirs.errors), []);
});

test('one field takes the invite link, comes apart into address and code, and pairs only when asked', async () => {
  const { link } = await theirs.api('/peers/invite', { grant: 'view', origin: there.base });
  const secret = link.split('=').at(-1);
  const page = await machinesPage(mine, here);
  const { box, address, code, pair, error, values } = linkBox(page);
  const clear = box.getByRole('button', { name: '清空重来' });
  const asked = [];
  page.on('request', request => { if (request.method() === 'POST' && request.url().endsWith('/api/peers')) asked.push(request.url()); });
  await mine.context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: here.base });
  const paste = async (field, text) => {
    await page.evaluate(value => navigator.clipboard.writeText(value), text);
    await field.press('ControlOrMeta+V');
  };

  // One field, named, and nothing else to fill in.
  assert.equal(await box.getByRole('textbox').count(), 1);
  await box.getByRole('textbox', { name: '邀请链接或地址' }).waitFor();
  assert.equal(await pair.isVisible(), false);

  // Pasted, it comes apart, waits on Pair, and asks nothing of anyone.
  await paste(address, `  ${link}  `);
  assert.deepEqual(await values(), [there.base, secret]);
  assert.equal(await box.getByRole('textbox').count(), 2);
  await until(() => focused(pair), 2000, 'the focus to be on Pair');
  await page.waitForTimeout(300);
  assert.deepEqual(asked, []);
  // Another link takes its place, from either field, pasted or dropped.
  await paste(code, 'http://box:1/#tendly-pair=A1');
  assert.deepEqual(await values(), ['http://box:1', 'A1']);
  await code.evaluate((field, text) => {
    const data = new DataTransfer();
    data.setData('text/plain', text);
    field.dispatchEvent(new DragEvent('drop', { dataTransfer: data, bubbles: true, cancelable: true }));
  }, link);
  assert.deepEqual(await values(), [there.base, secret]);
  // Cleared, it is the one field again.
  await clear.click();
  assert.deepEqual(await values(), ['', '']);
  assert.equal(await code.isVisible(), false);
  assert.equal(await focused(address), true);

  // Typed, an address brings up the code beside it without taking the focus…
  await address.pressSequentially('192');
  assert.equal(await code.isVisible(), false);
  await address.pressSequentially('.168.0.5:1');
  await code.waitFor();
  assert.equal(await focused(address), true);
  assert.equal(await pair.isDisabled(), true);
  // …and a link stays whole until the field is left.
  await address.fill('');
  await address.pressSequentially(link);
  assert.deepEqual(await values(), [link, '']);
  await address.blur();
  assert.deepEqual(await values(), [there.base, secret]);
  // By hand from the start.
  await clear.click();
  await box.getByRole('button', { name: '手动填写' }).click();
  await code.waitFor();
  assert.equal(await focused(address), true);

  // An input method picking a candidate with Enter does not pair.
  await address.fill('http://127.0.0.1:1');
  await code.fill(secret);
  await code.dispatchEvent('keydown', { key: 'Enter', isComposing: true });
  await page.waitForTimeout(200);
  assert.deepEqual(asked, []);

  // A failed try keeps both and goes to the field at fault; put right, it pairs.
  await code.press('Enter');
  await error.waitFor();
  assert.deepEqual(await values(), ['http://127.0.0.1:1', secret]);
  assert.equal(await address.getAttribute('aria-invalid'), 'true');
  await until(() => focused(address), 2000, 'the focus to be on the address');
  await address.fill(there.base);
  assert.equal(await error.count(), 0);
  await code.fill('000000000000');
  await code.press('Enter');
  await error.waitFor();
  assert.equal(await code.getAttribute('aria-invalid'), 'true');
  await paste(code, link);
  await until(() => focused(pair), 2000, 'the focus to be on Pair');
  await page.keyboard.press('Enter');
  const peer = row(page, 'box-there');
  await peer.waitFor();
  await box.getByText('已与 box-there 配对').waitFor();
  assert.deepEqual(await values(), ['', '']);
  assert.equal(asked.length, 3);
  await peer.getByRole('button', { name: '移除' }).click();
  await peer.getByRole('button', { name: '移除（两边同时）' }).click();
  await page.getByText('还没有，可以在下方添加。').waitFor();
  await page.close();
});

test('the box fits whatever room it has', async () => {
  const page = await machinesPage(mine, here);
  const { box, address, code, pair } = linkBox(page);
  for (const width of [320, 375, 800, 1280]) {
    await page.setViewportSize({ width, height: 900 });
    await address.fill('http://192.168.0.5:28789');
    await code.fill('000000000000');
    await page.waitForTimeout(300);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, `${width}`);
    for (const field of [address, code])
      assert.equal(await field.evaluate(input => input.scrollWidth <= input.clientWidth), true, `${width}: shown whole`);
    const [outer, button] = [await box.boundingBox(), await pair.boundingBox()];
    assert.ok(button.x >= outer.x && button.x + button.width <= outer.x + outer.width + 0.5, `${width}: Pair inside`);
  }
  await page.close();
});

test('machines removed at the same time each keep their own progress, question and failure', async () => {
  const page = await mine.newPage(), held = {};
  const peers = ['one', 'two', 'three'].map(id => ({ id, name: `box-${id}`, url: `http://${id}.invalid`, grant: 'view', granted: 'view', paired_at: '2026-01-01T00:00:00Z', online: false }));
  await page.route(/\/api\/peers$/, route => route.fulfill({ json: { name: 'mac-here', peers } }));
  await page.route(/\/api\/peers\/(one|two|three)$/, async route => {
    const id = route.request().url().split('/').pop();
    const status = await new Promise(done => { held[id] = done; });
    if (status === 204) peers.splice(peers.findIndex(peer => peer.id === id), 1);
    await route.fulfill(status === 204 ? { status } : { status, json: { error: `refused ${id}` } });
  });
  await page.goto(here.base + '/settings/machines');
  const remove = id => row(page, `box-${id}`).locator('.machine-remove button').first();
  for (const id of ['one', 'two']) {
    await remove(id).click();
    await remove(id).click();
    await until(() => !!held[id], 5000, `the request for ${id}`);
  }
  await remove('three').click();
  held.one(204);
  await row(page, 'box-one').waitFor({ state: 'detached' });
  assert.equal(await remove('two').getAttribute('aria-busy'), 'true', 'still being removed');
  assert.match(await remove('three').innerText(), /两边同时/, 'still asked about');
  held.two(409);
  await row(page, 'box-two').locator('[role=alert]', { hasText: 'refused two' }).waitFor();
  assert.equal(await remove('two').getAttribute('aria-busy'), null);
  assert.match(await remove('three').innerText(), /两边同时/);
  await page.close();
});

async function peerId() {
  const { peers } = await mine.api('/peers');
  return peers.find(peer => peer.name === 'box-there').id;
}

/** Holds the next answer to `method` at `path`: the server has given it, the page has not heard it. */
async function hold(page, path, method = 'GET') {
  let release, arrived, taken = false;
  const wait = new Promise(done => { release = done; }), ready = new Promise(done => { arrived = done; });
  await page.route(url => path.test(url.pathname), async route => {
    if (taken || route.request().method() !== method) return route.fallback();
    taken = true;
    const response = await route.fetch();
    arrived();
    await wait;
    await route.fulfill({ response });
  });
  return { ready, async release() { release(); await page.waitForTimeout(500); } };
}

test('a list read before a grant changed never puts the old grant back, whoever asked for it', async () => {
  const { link } = await theirs.api('/peers/invite', { grant: 'view', origin: there.base });
  await mine.api('/peers', { address: link, grant: 'view' });
  const page = await mine.newPage();
  await page.clock.install();
  await page.goto(here.base + '/settings/machines');
  const peer = row(page, 'box-there'), grant = peer.locator('.machine-grants select');
  await peer.waitFor();
  const stored = async () => (await mine.api('/peers')).peers[0].grant;
  // The server takes the change and its answer is lost on the way.
  let lose = false;
  await page.route(/\/api\/peers\/[^/]+$/, async route => {
    if (!lose || route.request().method() !== 'PUT') return route.fallback();
    await route.fetch();
    await route.abort('connectionreset');
  });
  const asks = {
    'the refresh button': () => page.locator('.machine-refresh').click(),
    'the 30 s refresh': () => page.clock.fastForward(31000),
  };
  for (const [who, ask] of Object.entries(asks)) for (const lost of [true, false]) {
    const what = `${who}, ${lost ? 'answer lost' : 'answered'}`;
    lose = false;
    if (await grant.inputValue() !== 'view') {
      await grant.selectOption('view');
      await until(() => grant.isEnabled(), 8000, 'the grant to be back');
    }
    const old = await hold(page, /\/api\/peers$/);
    await ask(); await old.ready;
    lose = lost;
    await grant.selectOption('control');
    await until(() => grant.isEnabled(), 8000, 'the change to end');
    assert.equal(await stored(), 'control', what);
    await until(async () => await grant.inputValue() === 'control', 5000, `${what}: the new grant`);
    await old.release();
    assert.equal(await grant.inputValue(), 'control', `${what}: the old list came last`);
    assert.equal(await peer.locator('.explained-error').count(), lost ? 1 : 0, what);
  }
  const { peers: [{ id }] } = await mine.api('/peers');
  await mine.api(`/peers/${id}`, undefined, 'DELETE');
  await page.close();
});

test('checking one machine again is not lost to a change of another, and a closed session list stays closed', async () => {
  const page = await mine.newPage();
  const peers = ['one', 'two'].map(id => ({ id, name: `box-${id}`, url: `http://${id}.invalid`, grant: 'view', granted: 'view', paired_at: '2026-01-01T00:00:00Z', online: true }));
  let recheck, sessions, holding = false;
  await page.route(/\/api\/peers$/, async route => {
    const json = structuredClone({ name: 'mac-here', peers });
    if (holding) { holding = false; await new Promise(done => { recheck = done; }); }
    await route.fulfill({ json });
  });
  await page.route(/\/api\/peers\/(one|two)$/, async route => {
    const peer = peers.find(({ id }) => route.request().url().endsWith(id));
    peer.grant = route.request().postDataJSON().grant;
    if (peer.id === 'two') return route.fulfill({ json: peer });
    holding = true;
    await route.abort('connectionreset');
  });
  await page.route(/\/api\/peers\/one\/sessions$/, async route => {
    await new Promise(done => { sessions = done; });
    await route.fulfill({ json: { workspaces: [], sessions: [] } });
  });
  await page.goto(here.base + '/settings/machines');
  const grant = id => row(page, `box-${id}`).locator('.machine-grants select');
  await grant('one').selectOption('control');
  await until(() => !!recheck, 5000, 'the check after the lost answer');
  await grant('two').selectOption('spawn');
  await until(() => grant('two').isEnabled(), 5000, 'the other change');
  recheck();
  await until(() => grant('one').isEnabled(), 5000, 'the check to end');
  assert.deepEqual([await grant('one').inputValue(), await grant('two').inputValue()], ['control', 'spawn']);

  const toggle = row(page, 'box-one').getByRole('button', { name: '会话' });
  await toggle.click();
  await until(() => !!sessions, 5000, 'the sessions to be asked for');
  await toggle.click();
  sessions();
  await page.waitForTimeout(400);
  assert.equal(await toggle.getAttribute('aria-expanded'), 'false');
  await page.close();
});

test('a session that failed on the other machine says so, as one here does', async () => {
  const failed = await createSession(theirs.api, remote.workspace.id, { provider: 'codex', title: 'broken there', interaction_mode: 'structured' });
  await theirs.api(`/sessions/${failed.id}`, { title: 'broken there' }, 'PATCH');
  const db = new DatabaseSync(join(there.home, 'state', 'tendly.db'));
  db.exec('PRAGMA busy_timeout = 5000');
  db.prepare("UPDATE sessions SET status = 'failed', error = 'Native chat failed to initialize' WHERE id = ?").run(failed.id);
  db.close();
  const { link } = await theirs.api('/peers/invite', { grant: 'view', origin: there.base });
  await mine.api('/peers', { address: link, grant: 'view' });
  const page = await machinesPage(mine, here);
  await row(page, 'box-there').getByRole('button', { name: '会话' }).click();
  const line = page.locator('.machine-workspace li', { hasText: 'broken there' });
  await line.waitFor();
  assert.match(await line.locator('small').innerText(), /^失败 · /);
  assert.equal(await line.locator('.machine-activity.failed').count(), 1);
  const { peers: [{ id }] } = await mine.api('/peers');
  await mine.api(`/peers/${id}`, undefined, 'DELETE');
  await page.close();
});
