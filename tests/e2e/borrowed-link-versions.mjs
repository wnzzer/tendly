// A machine that only calls (`mac`) and the one it is paired with (`box`),
// where one or both are the released 0.1.177, from before one could be used
// over the connection the other keeps: what each can do then, and what becomes
// of a pairing made with it once both are updated in place.
// Not part of the suite, for it needs that program:
//   npm pack @wnzzer/tendly-darwin-arm64@0.1.177      (in an empty directory; unpack it)
//   TENDLY_E2E_OLD_SERVER=…/package/bin/tendly-server node --test tests/e2e/borrowed-link-versions.mjs
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { describe, test } from 'node:test';
import { endpointFor, openBrowser, startGateway, until } from './harness.mjs';
import { ALONE, linked, over, terminal } from './remote-rig.mjs';

const OLD = process.env.TENDLY_E2E_OLD_SERVER;
if (!OLD) throw Error('TENDLY_E2E_OLD_SERVER names no program of an older version');

/** Those that run it now: its number does not tell, a build before the next release has the same. */
const older = new Set();

/** The two, each on its version, paired by mac, which lets box do everything. */
async function pair(t, { box: boxOld, mac: macOld }) {
  const [box, mac] = await Promise.all([
    startGateway({ host: 'localhost', env: base => ({ ...ALONE, TENDLY_INSTANCE_LABEL: 'box', TENDLY_PUBLIC_URL: `${base}/` }) }),
    startGateway({ env: () => ({ ...ALONE, TENDLY_INSTANCE_LABEL: 'mac' }) }),
  ]);
  t.after(async () => { await box.stop(); await mac.stop(); });
  for (const [gateway, old] of [[box, boxOld], [mac, macOld]]) if (old) { await gateway.down(); gateway.become(OLD); older.add(gateway); await gateway.up(); }
  const [boxs, macs] = await Promise.all([openBrowser(box), openBrowser(mac)]);
  t.after(async () => { await boxs.close(); await macs.close(); });
  const rig = { box, mac, boxs, macs };
  for (const [gateway, browser, name] of [[box, boxs, 'Films'], [mac, macs, 'Shop']]) {
    const workspace = await browser.api('/workspaces', { name, root_path: gateway.workspace });
    const endpoint = await endpointFor(browser.api, 'claude_code');
    const talk = await browser.api(`/workspaces/${workspace.id}/sessions`, { provider: 'claude_code', title: `talk on ${name}`, endpoint_profile_id: endpoint.id, interaction_mode: 'structured' });
    Object.assign(rig, { [name]: { workspace, endpoint, talk } });
  }
  const { code } = await boxs.api('/peers/invite', { grant: 'control', origin: box.base });
  await macs.api('/peers', { address: box.base, code, grant: 'control' });
  return rig;
}
/** Leaves out of what went wrong on the pages what has to. */
const forgive = (browser, known) => browser.errors.splice(0, Infinity, ...browser.errors.filter(error => !known.test(error)));
const peer = async browser => (await browser.api('/peers')).peers[0];
async function settings(browser, gateway) {
  const page = await browser.newPage();
  await page.goto(gateway.base + '/settings/machines');
  await page.locator('.machine-row').waitFor();
  return page;
}
/** Mac uses box, as it always could: a conversation there from its own window. */
async function macUsesBox({ box, mac, macs, Films }) {
  const page = await macs.newPage();
  await page.goto(mac.base + '/');
  const before = (await over(mac, (await peer(macs)).id).json('GET', `/sessions/${Films.talk.id}/conversation`)).events.length;
  const { title } = await over(mac, (await peer(macs)).id).json('GET', `/sessions/${Films.talk.id}`);
  await page.locator('.other-machine[data-machine="box"] .other-machine-session', { hasText: title }).click();
  const input = page.locator('.remote-pane[data-machine="box"] textarea[data-pane-input]').filter({ visible: true });
  await input.fill('hello from mac');
  await page.locator('.remote-pane button.chat-send:not(.chat-stop):not([disabled])').waitFor();
  await input.press('Enter');
  await until(async () => (await over(mac, (await peer(macs)).id).json('GET', `/sessions/${Films.talk.id}/conversation`)).events.slice(before).some(event => event.type === 'turn' && event.status === 'completed'), 15000, 'an answer on box');
  await page.close();
  // Which asks its own machine for the models of an endpoint of the other one.
  if (older.has(mac)) forgive(macs, /^404 GET .*\/endpoint-profiles\/[^/]+\/models/);
}
async function boxCannotUseMac({ box, boxs, macs, Shop }) {
  const there = over(box, (await peer(boxs)).id), count = (await macs.api('/sessions')).length;
  assert.ok((await there.call('GET', `/sessions/${Shop.talk.id}`)).status >= 400);
  assert.ok((await there.call('POST', `/workspaces/${Shop.workspace.id}/sessions`, { provider: 'terminal', title: 'no' })).status >= 400);
  assert.equal((await macs.api('/sessions')).length, count);
}
/** Everything a pairing of full control lets box do, over the connection mac keeps. */
async function boxUsesMac({ box, mac, boxs, macs, Shop }) {
  const { id } = await peer(boxs), there = over(box, id);
  assert.ok(JSON.stringify((await boxs.api('/peers/sessions')).machines[0].sessions).includes(Shop.talk.id), 'its sessions from before');
  assert.equal((await there.call('GET', `/workspaces/${Shop.workspace.id}/file?path=README.md`)).status, 200);
  assert.ok((await there.call('POST', `/sessions/${Shop.talk.id}/conversation/message`, { id: crypto.randomUUID(), content: 'hello from box' })).status < 300);
  await until(async () => (await macs.api(`/sessions/${Shop.talk.id}/conversation`)).events.some(event => event.type === 'turn' && event.status === 'completed'), 15000, 'an answer on mac');
  const shell = await there.json('POST', `/workspaces/${Shop.workspace.id}/sessions`, { provider: 'terminal', title: 'shell' });
  await there.json('POST', `/sessions/${shell.id}/start`, {});
  const on = terminal(box, id, shell.id);
  await on.open; await on.ready();
  on.type('echo typed-$((40+2)); pwd\n');
  await until(() => /typed-42/.test(on.text) && on.text.includes(mac.home.split('/').at(-1)), 10000, 'its terminal');
  on.socket.close();
}
/** Mac's question appears, nothing is let through before the answer, and after it everything is. */
async function allowed(rig, ms = 60000) {
  const { mac, macs, boxs } = rig;
  const page = await settings(macs, mac), notice = page.locator('.machine-confirm'), from = performance.now();
  await notice.waitFor({ timeout: ms });
  const after = Math.round((performance.now() - from) / 100) / 10;
  assert.match(await notice.innerText(), /box 可以通过这台电脑建立的连接使用本机，你允许后才会生效[\s\S]*完全控制/);
  await boxCannotUseMac(rig);
  await until(async () => (await peer(boxs)).link === 'waiting', ms, 'box to say that it waits');
  await notice.getByRole('button', { name: '允许' }).click();
  await linked(boxs.api, (await peer(boxs)).id);
  await boxUsesMac(rig);
  await macUsesBox(rig);
  await page.close();
  return after;
}
const renew = gateway => { gateway.become(); older.delete(gateway); };
const update = async gateway => { await gateway.down(); renew(gateway); await gateway.up(); };
/** Who is paired with whom, and by which keys, without the keys. */
const pairing = async gateway => JSON.parse(await readFile(join(gateway.home, 'state/peers.json'), 'utf8'));
const same = (was, now) => {
  const of = file => JSON.stringify((file.peers ?? file).map(({ id, token, inbound, grant }) => [id, token, inbound, grant]));
  assert.ok(of(was) === of(now), 'the pairing is the one there was');
};
/** Tailscale is hidden from these, so looking for machines on it is refused. */
const quiet = ({ boxs, macs }) => { for (const browser of [boxs, macs]) forgive(browser, /^409 GET \/api\/peers\/discover$/); assert.deepEqual([boxs.errors, macs.errors], [[], []]); };

describe('with 0.1.177', { concurrency: 3 }, () => {
  for (const [name, versions] of [['mac is updated and box is not', { box: true }], ['box is updated and mac is not', { mac: true }]])
    test(`${name}: it goes one way, as it did`, async t => {
      const rig = await pair(t, versions);
      const pages = await Promise.all([settings(rig.boxs, rig.box), settings(rig.macs, rig.mac)]);
      await macUsesBox(rig);
      await boxCannotUseMac(rig);
      await until(async () => (await peer(rig.macs)).online, 10000, 'mac to reach box');
      if (versions.mac) await until(async () => { await pages[0].locator('.machine-refresh').click(); return /更新那台电脑上的 Tendly 后，两边就都能用/.test(await pages[0].locator('.machine-row').innerText()); }, 20000, 'box to say that mac is to be updated');
      assert.equal(await pages[1].locator('.machine-confirm').count(), 0);
      forgive(rig.boxs, /^(409|502) (GET|POST) \/api\/machines\//);
      quiet(rig);
    });

  test('both are updated: mac asks once, and then box uses it with no new pairing', async t => {
    const rig = await pair(t, { box: true, mac: true });
    await macUsesBox(rig);
    await boxCannotUseMac(rig);
    const was = [await pairing(rig.box), await pairing(rig.mac)];
    await Promise.all([rig.box.down(), rig.mac.down()]);
    renew(rig.box); renew(rig.mac);
    await Promise.all([rig.box.up(), rig.mac.up()]);
    t.diagnostic(`asked after ${await allowed(rig)} s`);
    same(was[0], await pairing(rig.box)); same(was[1], await pairing(rig.mac));
    // Started again, neither asks a second time.
    await Promise.all([rig.box.down(), rig.mac.down()]);
    await Promise.all([rig.box.up(), rig.mac.up()]);
    await linked(rig.boxs.api, (await peer(rig.boxs)).id);
    assert.equal((await peer(rig.macs)).link, null);
    quiet(rig);
  });

  for (const [name, first, last] of [['box', 'box', 'mac'], ['mac', 'mac', 'box']])
    test(`${name} is updated first and the other later: one way in between, then the same`, async t => {
      const rig = await pair(t, { box: true, mac: true });
      const was = [await pairing(rig.box), await pairing(rig.mac)];
      await update(rig[first]);
      await macUsesBox(rig);
      await boxCannotUseMac(rig);
      assert.notEqual((await peer(rig.macs)).link, 'confirm', 'nothing to allow yet');
      await update(rig[last]);
      t.diagnostic(`asked after ${await allowed(rig)} s`);
      same(was[0], await pairing(rig.box)); same(was[1], await pairing(rig.mac));
      quiet(rig);
    });
});
