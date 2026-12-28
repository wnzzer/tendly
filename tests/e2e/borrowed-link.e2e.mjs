// Everything one machine does with another, the other way round: `mac` listens
// on itself only and has no address to give, `box` is the one it pairs with,
// and all that box asks of it goes over the connection mac keeps. Two real
// gateways, and between them a line that can be cut or go silent.
// What the pages say of such a machine, and starting a session and reading a
// file from the window, is in machines-link.e2e.mjs; meeting an older version,
// and updating from one, in borrowed-link-versions.mjs, which needs its program.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash, randomBytes, randomUUID } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { after, afterEach, before, test } from 'node:test';
import { openBrowser, startGateway, until } from './harness.mjs';
import { ALONE, cable, commit, forgetBothWays, linked, over, startRig, terminal } from './remote-rig.mjs';

let rig, shop, there, talk;
before(async () => {
  rig = await startRig({ borrowed: true });
  // Its own workspace of the same repository, as mac knows it.
  shop = (await rig.theirs.api('/workspaces')).find(({ name }) => name === 'shop');
  there = over(rig.here, rig.machine);
}, { timeout: 60000 });
afterEach(() => { rig.line.mend(); return rig.mine.reset(); });
after(() => rig?.close());

const git = (cwd, ...args) => execFileSync('git', args, { cwd, encoding: 'utf8' }).trim();
const mac = async () => (await rig.mine.api('/peers')).peers.find(({ id }) => id === rig.machine);
const box = async () => (await rig.theirs.api('/peers')).peers[0];
const back = () => linked(rig.mine.api, rig.machine);
/** A conversation on mac, made from box as its window makes one. */
const make = (title, provider = 'claude_code') => there.json('POST', `/workspaces/${shop.id}/sessions`, { provider, title, ...(provider === 'claude_code' && { endpoint_profile_id: rig.remote.id, interaction_mode: 'structured' }) });
async function openShell(title) {
  const { id } = await make(title, 'terminal');
  await there.json('POST', `/sessions/${id}/start`, {});
  return id;
}
const say = (id, content) => there.call('POST', `/sessions/${id}/conversation/message`, { id: randomUUID(), content, target_ref: { kind: 'session', id } });
const eventsOf = async id => (await rig.theirs.api(`/sessions/${id}/conversation`)).events;
const heard = async (id, text) => (await eventsOf(id)).filter(event => event.type === 'message' && event.role === 'user' && event.text === text).length;
const answers = async id => (await eventsOf(id)).filter(event => event.type === 'turn' && event.status === 'completed').length;

const side = page => page.locator('.other-machine[data-machine="mac"]');
/** Box's window with a session of mac in front, by the title it has now. */
async function show(id) {
  const { title } = await rig.theirs.api(`/sessions/${id}`);
  const page = await rig.mine.newPage();
  await page.goto(rig.here.base + '/');
  await side(page).locator('.other-machine-session', { hasText: title }).click();
  const pane = page.locator('.remote-pane[data-machine="mac"]').filter({ visible: true });
  await pane.waitFor();
  return { page, pane };
}

test('full control from before this does nothing until it is allowed on mac, and then all of it', async () => {
  // Both start anew, as after an update, and mac's file says what an older version wrote.
  await rig.there.down();
  await forgetBothWays(rig.there);
  await rig.here.restart();
  await rig.there.up();
  await until(async () => (await mac()).link === 'waiting', 30000, 'box to hear that it waits');
  assert.equal((await box()).link, 'confirm');
  const count = (await rig.theirs.api('/sessions')).length;
  for (const [method, path, body] of [['GET', `/workspaces/${shop.id}`], ['POST', `/workspaces/${shop.id}/sessions`, { provider: 'terminal', title: 'not yet' }], ['GET', `/workspaces/${shop.id}/file?path=README.md`]])
    assert.ok((await there.call(method, path, body)).status >= 400, `${method} ${path}`);
  assert.equal((await rig.theirs.api('/sessions')).length, count, 'nothing was started');

  const page = await rig.theirs.newPage();
  await page.goto(rig.there.base + '/settings/machines');
  await page.locator('.machine-confirm').getByRole('button', { name: '允许' }).click();
  await back();
  assert.equal((await box()).grant, 'control');
  talk = (await make('talk')).id;
  await openShell('shell');
  assert.deepEqual((await rig.theirs.api('/sessions')).map(({ title }) => title).sort(), ['shell', 'talk']);
  await page.close();
});

test('its workspaces, endpoints and models are read, and what is only its own is not', async () => {
  const listed = (await rig.mine.api('/peers/sessions')).machines[0];
  assert.deepEqual(listed.workspaces.map(({ name }) => name), ['shop']);
  assert.ok(listed.sessions.some(({ id }) => id === talk));
  assert.ok((await there.json('GET', '/endpoint-profiles')).some(({ id }) => id === rig.remote.id));
  assert.match(JSON.stringify(await there.json('GET', `/endpoint-profiles/${rig.remote.id}/models`)), /fixture-model/);
  const { endpoints } = await rig.mine.api(`/peers/${rig.machine}/endpoints`);
  assert.ok(endpoints.find(({ id }) => id === rig.remote.id).usable);
  for (const [method, path] of [['POST', `/sessions/${talk}/launch-plan`], ['GET', '/host/roots'], ['GET', '/peers'], ['GET', '/auth']])
    assert.equal((await there.call(method, path, method === 'POST' ? {} : undefined)).status, 403, path);
});

test('a conversation there goes on from here: words, a file and a picture, and what it asks', async () => {
  const { page, pane } = await show(talk);
  const input = pane.locator('textarea[data-pane-input]');
  const send = async text => {
    await input.fill(text);
    await pane.locator('button.chat-send:not(.chat-stop):not([disabled])').waitFor();
    await input.press('Enter');
  };
  await input.click();
  await send('first words');
  await pane.getByText('Hello 🦊').first().waitFor();

  const picture = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');
  const notes = randomBytes(300_000);
  await pane.locator('input[type=file]').setInputFiles([{ name: 'dot.png', mimeType: 'image/png', buffer: picture }, { name: 'notes.bin', mimeType: 'application/octet-stream', buffer: notes }]);
  await until(async () => await pane.locator('.chat-attachments li').count() === 2, 10000, 'both to be attached');
  await send('see these');
  const image = pane.locator('.chat-attached-images img').first();
  await image.waitFor();
  await until(() => image.evaluate(at => at.complete && at.naturalWidth === 1), 10000, 'the picture to be shown');
  // In mac's directory, byte for byte, and named to its client.
  const said = (await eventsOf(talk)).find(event => event.role === 'user' && event.text?.includes('see these')).text;
  const path = /[^\s`"'()]*notes[^\s`"'()]*\.bin/.exec(said)[0];
  assert.deepEqual(await readFile(path.startsWith('/') ? path : join(rig.there.home, 'shop', path)), notes);

  await until(async () => await answers(talk) === 2, 10000, 'the second answer');
  await send('danger');
  const allow = pane.getByRole('button', { name: /^(允许|批准|允许一次)/ }).first();
  await allow.waitFor();
  assert.equal((await rig.mine.api('/peers/sessions')).machines[0].sessions.find(({ id }) => id === talk).activity, 'waiting_for_approval');
  await allow.click();
  await until(async () => await answers(talk) === 3, 10000, 'it to go on');
  await send('hold');
  await pane.locator('.chat-stop').click();
  await pane.locator('.chat-stop').waitFor({ state: 'detached' });
  assert.ok(!(await rig.mine.api('/sessions')).some(({ id }) => id === talk), 'it stays the session of mac');
  assert.deepEqual(rig.mine.errors, []);
  await page.close();
});

test('an agent here starts a session there, follows it up and reads its answer', async () => {
  const [{ id: workspace }] = await rig.mine.api('/workspaces');
  const agent = await rig.mine.api(`/workspaces/${workspace}/sessions`, { provider: 'claude_code', title: 'asks', endpoint_profile_id: rig.local.id, interaction_mode: 'structured' });
  const ask = async (name, args) => {
    const before = (await rig.events(rig.mine.api, agent.id)).length;
    await rig.tool(rig.mine.api, agent.id, name, { machine: 'mac', ...args });
    let answer;
    await until(async () => (answer = (await rig.events(rig.mine.api, agent.id)).slice(before).find(event => event.role === 'assistant' && event.text?.startsWith('tendly-call:'))), 20000, name);
    return answer.text;
  };
  assert.match(await ask('tendly_list', { what: 'endpoints' }), /Claude there/);
  // The person here is asked first, in the window.
  const page = await rig.mine.newPage();
  await page.goto(rig.here.base + '/');
  await side(page).locator('.other-machine-session').first().waitFor();
  const [started] = await Promise.all([
    ask('tendly_spawn', { provider: 'claude_code', prompt: 'look around', workspace: 'shop', endpoint_id: rig.remote.id, title: 'asked by box' }),
    page.locator('.agent-request .primary').click(),
  ]);
  const child = (await rig.theirs.api('/sessions')).find(({ title }) => title.includes('asked by box'));
  assert.ok(child, `it runs on mac: ${started}`);
  await until(async () => await answers(child.id) === 1, 15000, 'its first answer');
  await ask('tendly_session', { action: 'message', session_id: child.id, text: 'and further' });
  await until(async () => await answers(child.id) === 2, 15000, 'its second answer');
  assert.match(await ask('tendly_session', { action: 'result', session_id: child.id }), /asked by box[\s\S]*idle/);
});

test('six conversations, two terminals and a large file at once each get their own and all of it', async () => {
  const talks = await Promise.all(Array.from({ length: 6 }, (_, index) => make(`at once ${index}`)));
  const shells = await Promise.all(['A', 'B'].map(async name => {
    const id = await openShell(`at once ${name}`);
    return { id, name, on: terminal(rig.here, rig.machine, id) };
  }));
  const sockets = talks.map(({ id }) => {
    const it = { said: '', closed: false };
    it.socket = new WebSocket(`${there.base.replace('http', 'ws')}/sessions/${id}/chat/ws`, { headers: there.headers });
    it.socket.onmessage = ({ data }) => { it.said += data; };
    it.socket.onclose = () => { it.closed = true; };
    it.open = new Promise((done, fail) => { it.socket.onopen = done; it.socket.onerror = () => fail(Error('no conversation')); });
    return it;
  });
  await Promise.all([...sockets, ...shells.map(({ on }) => on)].map(({ open }) => open));
  await Promise.all(shells.map(({ on }) => on.ready()));

  const file = randomBytes(20 << 20), hash = bytes => createHash('sha256').update(bytes).digest('hex');
  const moved = (async () => {
    const sent = await there.call('POST', `/sessions/${talks[0].id}/attachments?name=large.bin`, file);
    assert.equal(sent.status, 200, JSON.stringify(sent.body));
    const read = await fetch(`${there.base}/sessions/${talks[0].id}/attachments?path=${encodeURIComponent(sent.body.path)}`, { headers: there.headers });
    assert.equal(read.status, 200);
    return hash(Buffer.from(await read.arrayBuffer()));
  })();
  for (const [index, { id }] of talks.entries()) assert.equal((await say(id, `stream:${200 + index}`)).status < 300, true);
  for (const { name, on } of shells) on.type(`for i in {1..500}; do echo "$i-of-${name}"; sleep 0.004; done; echo "end-$((40+2))-${name}"\n`);

  await Promise.all([
    ...sockets.map((it, index) => until(() => it.said.includes(`streamed ${200 + index} pieces`), 40000, `conversation ${index}`)),
    ...shells.map(({ name, on }) => until(() => on.text.includes(`end-42-${name}`), 40000, `terminal ${name}`)),
  ]);
  assert.equal(await moved, hash(file), 'the file came back as it was sent');
  for (const [index, it] of sockets.entries()) {
    assert.deepEqual([...new Set(it.said.match(/streamed \d+ pieces/g))], [`streamed ${200 + index} pieces`]);
    for (const word of [0, 100, 198]) assert.ok(it.said.includes(`word${word} `), `word ${word} of conversation ${index}`);
  }
  for (const { name, on } of shells) {
    const lines = [...on.text.matchAll(/^(\d+)-of-([AB])\r?$/gm)];
    assert.deepEqual(lines.map(([, line]) => +line), Array.from({ length: 500 }, (_, i) => i + 1), `every line of ${name}, in order`);
    assert.ok(lines.every(([, , of]) => of === name));
  }
  assert.ok([...sockets, ...shells.map(({ on }) => on)].every(({ closed }) => !closed), 'none was cut off');
  assert.equal((await mac()).via, 'borrowed');
  for (const { socket } of [...sockets, ...shells.map(({ on }) => on)]) socket.close();
  // The side bar names eight sessions of a machine: leave room for those the tests below open.
  for (const { id } of [...talks, ...shells]) await rig.theirs.api(`/sessions/${id}/archive`, { archived: true }, 'PATCH');
});

const lose = (name, gone) =>
  test(`the line is ${name}: the page says so, nothing is sent twice, and the terminal goes on by itself`, async () => {
    const { page, pane } = await show(await openShell(`shell ${name}`));
    const run = async text => {
      // Typed again if the terminal had not yet connected.
      const said = pane.getByText(`${text}-42`).first();
      await until(async () => {
        await pane.locator('.wterm-surface').click();
        await page.keyboard.type(`echo ${text}-$((40+2))`); await page.keyboard.press('Enter');
        return said.waitFor({ timeout: 3000 }).then(() => true, () => false);
      }, 20000, `the terminal to answer ${text}`);
    };
    await run(`before-${name}`);
    gone();
    const sent = await say(talk, `while ${name}`);
    assert.ok([502, 504].includes(sent.status), String(sent.status));
    await pane.locator('.remote-pane-down').waitFor({ timeout: 45000 });
    await side(page).locator('.other-machine-dot.offline').waitFor({ timeout: 45000 });
    assert.equal((await mac()).online, false);
    assert.equal(await heard(talk, `while ${name}`), 0);

    rig.line.mend();
    await back();
    await pane.locator('.remote-pane-down').waitFor({ state: 'detached', timeout: 30000 });
    await side(page).locator('.other-machine-dot.online').waitFor({ timeout: 40000 });
    await run(`after-${name}`);
    const count = await answers(talk);
    assert.ok((await say(talk, `again ${name}`)).status < 300);
    await until(async () => await answers(talk) === count + 1, 10000, 'an answer');
    assert.deepEqual([await heard(talk, `while ${name}`), await heard(talk, `again ${name}`)], [0, 1]);
    await page.close();
  });

const restart = (name, gateway) =>
  test(`${name} is started again: a conversation left open on the page goes on`, async () => {
    const { page, pane } = await show(talk);
    const input = pane.locator('textarea[data-pane-input]');
    await input.waitFor();
    await gateway().down();
    if (name === 'mac') await pane.locator('.remote-pane-down').waitFor({ timeout: 45000 });
    await gateway().up();
    await back();
    await pane.locator('.remote-pane-down').waitFor({ state: 'detached', timeout: 30000 });
    const count = await answers(talk);
    await input.click();
    await input.fill(`after ${name}`);
    await pane.locator('button.chat-send:not(.chat-stop):not([disabled])').waitFor({ timeout: 30000 });
    await input.press('Enter');
    await until(async () => await answers(talk) === count + 1, 20000, 'an answer');
    assert.equal(await heard(talk, `after ${name}`), 1);
    await page.close();
  });

// Mac waits longer from one loss to the next, up to a minute, until the
// connection held for one or mac is started again: that comes between the two long ones.
restart('box', () => rig.here);
lose('cut', () => rig.line.cut());
restart('mac', () => rig.there);
lose('silent', () => rig.line.silence());

test('a ticket goes there with code mac does not have, and its commit and report come back', async () => {
  await commit(rig.here.workspace, 'only-on-box.txt');
  const base = git(rig.here.workspace, 'rev-parse', 'HEAD');
  assert.throws(() => execFileSync('git', ['cat-file', '-e', base], { cwd: join(rig.there.home, 'shop'), stdio: 'ignore' }));
  await rig.plan('Export');
  const worker = await rig.worker('Export', 'finished');
  assert.equal(git(worker.checkout_path, 'show', 'HEAD:only-on-box.txt'), '42');
  await commit(worker.checkout_path, 'total.txt');
  const head = git(worker.checkout_path, 'rev-parse', 'HEAD');
  await rig.tool(rig.theirs.api, worker.id, 'tendly_report', { state: 'ready', summary: 'The total is right' });
  await rig.settled('Export', ticket => ticket.stage === 'delivered', 'to pass its check here');
  const done = await rig.find('Export');
  assert.equal(git(rig.here.workspace, 'rev-parse', done.checkout_branch), head);
  const { reports } = await rig.mine.api(`/sessions/${done.session_id}/reports`);
  assert.ok(reports.some(({ state, summary }) => state === 'ready' && summary === 'The total is right'));
});

test('allowed less on mac, an open terminal closes and nothing more is started; allowed again, it works', async () => {
  // The one from before ended with mac: this long a temporary directory leaves no room for a terminal's own host.
  const shell = await openShell('shell again'), on = terminal(rig.here, rig.machine, shell);
  await on.open;
  const { id } = await box();
  await rig.theirs.api(`/peers/${id}`, { grant: 'view' }, 'PUT');
  await until(() => on.closed, 10000, 'the terminal to close');
  await back();
  for (const [method, path, body] of [['POST', `/workspaces/${shop.id}/sessions`, { provider: 'terminal', title: 'no' }], ['GET', `/workspaces/${shop.id}/file?path=README.md`], ['POST', `/sessions/${talk}/conversation/message`, { id: randomUUID(), content: 'no' }]])
    assert.equal((await there.call(method, path, body)).status, 403, path);
  await assert.rejects(terminal(rig.here, rig.machine, shell).open);
  assert.ok((await rig.mine.api('/peers/sessions')).machines[0].sessions.length, 'looking is still allowed');

  await rig.theirs.api(`/peers/${id}`, { grant: 'control' }, 'PUT');
  await until(async () => (await there.call('GET', `/workspaces/${shop.id}/file?path=README.md`)).status === 200, 30000, 'it to work again');
});

test('ended on box, the pairing is gone on mac as well', async () => {
  await rig.mine.api(`/peers/${rig.machine}`, undefined, 'DELETE');
  await until(async () => !(await rig.theirs.api('/peers')).peers.length, 10000, 'mac to have no such machine');
  assert.equal((await there.call('GET', `/sessions/${talk}`)).status, 404);
  const kept = await readFile(join(rig.there.home, 'state/peers.json'), 'utf8');
  assert.doesNotMatch(kept, /"token"/);
});

test('used at its address again, a terminal of a machine that was reached the other way round ends with full control and with the pairing', { timeout: 120000 }, async t => {
  // Two of its own, where mac has an address as well: box uses it as soon as the line there is up.
  const line = await cable();
  line.cut();
  const named = (label, address) => base => ({ ...ALONE, TENDLY_INSTANCE_LABEL: label, TENDLY_PUBLIC_URL: address ?? base, TENDLY_ALLOWED_ORIGINS: line.base });
  const [far, near] = await Promise.all([startGateway({ host: 'localhost', env: named('box') }), startGateway({ env: named('mac', line.base) })]);
  line.lead(new URL(near.base).port);
  const [mine, theirs] = await Promise.all([openBrowser(far), openBrowser(near)]);
  t.after(async () => { await mine.close(); await theirs.close(); await far.stop(); await near.stop(); await line.close(); });
  const workspace = await theirs.api('/workspaces', { name: 'Remote', root_path: near.workspace });
  const { code } = await mine.api('/peers/invite', { grant: 'control', origin: far.base });
  await theirs.api('/peers', { address: far.base, code, grant: 'control', origin: line.base });
  const mac = async () => (await mine.api('/peers')).peers[0], { id } = await mac(), box = (await theirs.api('/peers')).peers[0].id;
  await linked(mine.api, id);
  line.mend();
  await until(async () => { const peer = await mac(); return peer.online && peer.via !== 'borrowed'; }, 40000, 'its address to be used');

  const to = over(far, id);
  async function typedInto(title) {
    const { id: shell } = await to.json('POST', `/workspaces/${workspace.id}/sessions`, { provider: 'terminal', title });
    await to.json('POST', `/sessions/${shell}/start`, {});
    const on = terminal(far, id, shell);
    await on.open;
    await on.ready();
    on.type('echo first-$((3+4))\n');
    await until(() => on.text.includes('first-7'), 10000, 'what was typed');
    assert.notEqual((await mac()).via, 'borrowed', 'it is reached at its address');
    return { shell, on };
  }
  /** Nothing typed after it counts, and the terminal itself is still there. */
  async function ended({ shell, on }, why) {
    await until(() => on.closed, 5000, `the terminal to close, ${why}`).catch(() => {});
    if (!on.closed) on.type('echo probe-$((3+4))\n');
    await new Promise(done => setTimeout(done, 500));
    assert.ok(!on.text.includes('probe-7'), `${why}: typed and done`);
    assert.ok(on.closed, `${why}: still open`);
    assert.equal((await theirs.api(`/sessions/${shell}`)).status, 'running', why);
  }
  const lowered = await typedInto('until lowered');
  await theirs.api(`/peers/${box}`, { grant: 'view' }, 'PUT');
  await ended(lowered, 'lowered');
  await assert.rejects(terminal(far, id, lowered.shell).open);

  await theirs.api(`/peers/${box}`, { grant: 'control' }, 'PUT');
  await until(async () => (await to.call('GET', `/workspaces/${workspace.id}`)).status === 200, 30000, 'it to work again');
  const removed = await typedInto('until removed');
  await theirs.api(`/peers/${box}`, undefined, 'DELETE');
  await ended(removed, 'removed');
});
