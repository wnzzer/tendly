// A steer that may have been sent, retried on a paired machine. One whose
// Tendly is from before messages could be asked after by their id does not
// hold a steer to its endpoint while a turn runs, so nothing is sent to it.
// `TENDLY_E2E_PEER_SERVER` and `TENDLY_E2E_PEER_WEB_DIR` name such a build to
// pair with; without them the other machine is this one's build, with that
// answer put in its mouth.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { createSession, endpointFor, openBrowser, startGateway, until } from './harness.mjs';

const OLD = process.env.TENDLY_E2E_PEER_SERVER, OLD_WEB = process.env.TENDLY_E2E_PEER_WEB_DIR;
let here, there, mine, theirs, workspace;
before(async () => {
  const machine = (name, more = {}) => base => ({ TENDLY_INSTANCE_LABEL: name, TENDLY_PUBLIC_URL: `${base}/`, ...more });
  [here, there] = await Promise.all([
    startGateway({ env: machine('mac-here') }),
    startGateway({ host: 'localhost', ...(OLD ? { server: OLD } : {}), env: machine('box-there', OLD_WEB ? { TENDLY_WEB_DIR: OLD_WEB } : {}) }),
  ]);
  [mine, theirs] = await Promise.all([openBrowser(here), openBrowser(there)]);
  workspace = await theirs.api('/workspaces', { name: 'There', root_path: there.workspace });
  await mine.api('/workspaces', { name: 'Here', root_path: here.workspace });
  const { code } = await theirs.api('/peers/invite', { grant: 'control', origin: there.base });
  await mine.api('/peers', { address: there.base, code, grant: 'spawn', origin: here.base });
});
afterEach(() => mine.reset());
after(async () => {
  await mine?.close(); await theirs?.close();
  await here?.stop(); await there?.stop();
});

const wait = ms => new Promise(done => setTimeout(done, ms));
const NO_ROUTE = route => route.fulfill({ status: 404, json: { error: 'API route not found' } });

/** A session there on the first of two endpoints, open in a tab here, with a steer into its running turn that got no answer. */
async function lostSteer(text) {
  const { endpoint_url } = await endpointFor(theirs.api, 'claude_code'), tag = randomUUID().slice(0, 8);
  const make = name => theirs.api('/endpoint-profiles', { name: `${name}-${tag}`, provider: 'claude_code', endpoint_url, environment: { FIXTURE_NAMED: { kind: 'literal', value: `${name}-${tag}` } } });
  const first = await make('A'), second = await make('B');
  const session = await createSession(theirs.api, workspace.id, { provider: 'claude_code', title: `remote ${tag}`, interaction_mode: 'structured', endpoint_profile_id: first.id });
  const page = await mine.newPage();
  await page.goto(here.base + '/');
  await page.locator('.other-machine[data-machine="box-there"] .other-machine-session', { hasText: session.title }).click();
  const pane = page.locator('.remote-pane[data-machine="box-there"]').filter({ visible: true }), input = pane.locator('textarea[data-pane-input]');
  await input.waitFor({ timeout: 15000 });
  const path = `/sessions/${session.id}`;
  const events = async () => (await theirs.api(`${path}/conversation`)).events;
  const said = async () => (await events()).filter(event => event.type === 'message' && event.role === 'user' && event.text === text).length;
  const post = (kind, content) => theirs.api(`${path}/conversation/${kind}`, { id: randomUUID(), content });
  const got = async profile => (await readFile(join(there.home, 'clients.log'), 'utf8')).split('\n').filter(Boolean).map(line => JSON.parse(line))
    .filter(line => line.event === 'received' && line.endpoint === profile.name && line.text.split('\n').at(-1) === text).length;
  /** Its turn over, on the other endpoint, and busy there with another turn. */
  const move = async () => {
    await theirs.api(`${path}/configuration`, { endpoint_profile_id: second.id, confirmed: true }, 'PATCH');
    await post('message', 'warm up');
    await until(async () => (await events()).filter(event => event.type === 'turn').at(-1)?.status === 'completed', 8000, 'the turn to end');
    await post('message', 'hold');
    await wait(500);
  };
  // What goes out for the message, in order: `ask` by id, then `steer`.
  const calls = [], answer = { ask: route => route.continue(), steer: route => route.abort('connectionfailed') };
  await page.route(/\/conversation\/(steer|message\/[^/]+)$/, route => {
    const kind = route.request().url().endsWith('/steer') ? 'steer' : 'ask';
    calls.push(kind);
    return answer[kind](route);
  });
  await input.fill('hold'); await input.press('Enter');
  await pane.locator('.chat-stop').waitFor();
  await input.fill(text); await input.press('Enter');
  const row = pane.locator('.chat-outgoing.is-unknown'), retry = row.getByRole('button', { name: '手动重试同一消息请求' });
  await row.waitFor();
  await post('steer', 'join');
  await pane.locator('.chat-stop').waitFor({ state: 'detached' });
  await until(() => retry.isEnabled(), 5000, 'the retry');
  await wait(300);
  calls.length = 0;
  answer.steer = route => route.continue();
  return { page, pane, input, row, retry, calls, answer, said, got, move, first, second };
}

test('a machine with an older Tendly is not sent the steer again, and the words stay', async () => {
  const { pane, input, row, retry, calls, answer, said, got, move, first, second } = await lostSteer('for A alone');
  // The endpoint changes once the retry is under way, whatever is sent first. The page may ask again by itself.
  let moved, asked;
  answer.steer = async route => { await (moved ??= move()); await route.continue(); };
  answer.ask = async route => {
    await (moved ??= move());
    if (!OLD) return NO_ROUTE(route);
    const response = await route.fetch();
    asked = [response.status(), await response.json()];
    await route.fulfill({ response });
  };
  await retry.click();
  await until(async () => calls.includes('steer') || /版本较旧.*升级/.test(await row.innerText()), 15000, 'an outcome');
  await wait(1000);
  assert.deepEqual({ steers: calls.filter(call => call === 'steer').length, stored: await said(), first: await got(first), second: await got(second) }, { steers: 0, stored: 0, first: 0, second: 0 });
  if (OLD) assert.deepEqual(asked, [404, { error: 'API route not found' }]);
  assert.match(await pane.locator('.chat-message.user').filter({ hasText: 'for A alone' }).innerText(), /可能已发出/);
  assert.equal(await input.inputValue(), '');
});

for (const [name, answer, why] of [
  ['that cannot be reached', route => route.abort('connectionfailed'), /没能核对.*连不上服务端/],
  ['that no longer has the session', route => route.fulfill({ status: 404, json: { error: 'Session not found' } }), /没能核对.*Session not found/],
])
  test(`a machine ${name} is not taken for an older one, and nothing is sent`, async () => {
    const lost = await lostSteer('kept here');
    lost.answer.ask = answer;
    await lost.retry.click();
    await until(async () => why.test(await lost.row.innerText()), 10000, 'why not');
    await wait(500);
    assert.doesNotMatch(await lost.row.innerText(), /版本较旧/);
    assert.ok(!lost.calls.includes('steer'));
    assert.equal(await lost.said(), 0);
    assert.equal(await lost.retry.isEnabled(), true);
  });

test('a machine with this version takes the retry, once', { skip: !!OLD }, async () => {
  const { pane, row, retry, calls, said, got, first } = await lostSteer('again please');
  await retry.click();
  await until(async () => await said() === 1, 10000, 'the message');
  await row.waitFor({ state: 'detached' });
  await pane.locator('.chat-message.user').filter({ hasText: 'again please' }).waitFor();
  assert.equal(calls[0], 'ask');
  assert.equal(calls.filter(call => call === 'steer').length, 1);
  await until(async () => await got(first) === 1, 5000, 'the client to have it');
});

test('a machine with this version refuses the retry when the endpoint changes on the way', { skip: !!OLD }, async () => {
  const { row, retry, answer, said, got, move, first, second } = await lostSteer('not for B');
  answer.steer = async route => { await move(); await route.continue(); };
  await retry.click();
  await until(async () => /换了端点/.test(await row.innerText()), 15000, 'why not');
  await wait(1000);
  assert.equal(await said(), 0);
  assert.deepEqual([await got(first), await got(second)], [0, 0]);
});
