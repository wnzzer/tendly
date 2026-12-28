// A machine that listens on itself only, used by the one it was paired with
// over the connection it makes: what each page says of it, allowing it, and
// starting a session and reading a file there from the other's own window. The
// same is done with a machine that is reached at an address.
// `TENDLY_E2E_SHOTS` names a directory for pictures, light and dark.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { endpointFor, openBrowser, startGateway, until } from './harness.mjs';

const shots = process.env.TENDLY_E2E_SHOTS;
const machine = (name, open) => base => ({ TENDLY_INSTANCE_LABEL: name, TENDLY_PUBLIC_URL: open ? `${base}/` : '', TENDLY_TAILSCALE: '', TENDLY_TAILSCALE_BIN: '/nonexistent/tailscale' });
let box, mac, direct, boxs, macs, directs;

before(async () => {
  [box, mac, direct] = await Promise.all([
    startGateway({ host: 'localhost', env: machine('box', true) }),
    startGateway({ env: machine('mac', false) }),
    startGateway({ env: machine('studio', true) }),
  ]);
  [boxs, macs, directs] = await Promise.all([openBrowser(box), openBrowser(mac), openBrowser(direct)]);
  for (const [gateway, browser, name] of [[mac, macs, 'Shop'], [direct, directs, 'Films']]) {
    await mkdir(join(gateway.workspace, 'src'));
    await writeFile(join(gateway.workspace, 'src/main.rs'), `// kept on ${name}\nfn main() {\n    println!("hello");\n}\n`);
    await browser.api('/workspaces', { name, root_path: gateway.workspace });
    await endpointFor(browser.api, 'claude_code');
    const { code } = await boxs.api('/peers/invite', { grant: 'control', origin: box.base });
    await browser.api('/peers', { address: box.base, code, grant: 'control', origin: gateway.base });
  }
  await boxs.api('/workspaces', { name: 'Here', root_path: box.workspace });
});
afterEach(() => boxs.reset());
after(async () => {
  await Promise.all([boxs, macs, directs].map(it => it?.close()));
  await Promise.all([box, mac, direct].map(it => it?.stop()));
});

const peer = async (browser, name) => (await browser.api('/peers')).peers.find(it => it.name === name);
async function shoot(page, name) {
  if (!shots) return;
  for (const colorScheme of ['light', 'dark']) {
    await page.emulateMedia({ colorScheme });
    await page.waitForTimeout(500);
    await page.screenshot({ path: join(shots, `${name}-${colorScheme}.png`) });
  }
  await page.emulateMedia({ colorScheme: 'light' });
}
async function machines(browser, gateway) {
  const page = await browser.newPage();
  await page.goto(gateway.base + '/settings/machines');
  await page.locator('.machine-row').first().waitFor();
  return page;
}
const rowOf = (page, name) => page.locator('.machine-row').filter({ has: page.locator('.machine-name strong', { hasText: name }) });
/** The row of `name`, once it says `said`. */
async function rowSaying(page, name, said) {
  const row = rowOf(page, name);
  await until(async () => {
    await page.locator('.machine-refresh').click();
    await page.waitForTimeout(300);
    return said.test(await row.innerText());
  }, 30000, `${name} to say ${said}`);
  return row;
}

test('a pairing from before this is allowed on that machine first, and both pages say so', async () => {
  // As an older version wrote it: nothing says that the person there knew.
  await mac.down();
  const file = join(mac.home, 'state/peers.json'), kept = await readFile(file, 'utf8');
  assert.match(kept, /"both_ways":\s*true/);
  await writeFile(file, kept.replace(/,\s*"both_ways":\s*true|"both_ways":\s*true,\s*/g, ''));
  // Both were just updated, so both start anew.
  await box.restart();
  await mac.up();
  await until(async () => (await peer(boxs, 'mac')).link === 'waiting', 30000, 'the box to hear that it waits');

  const far = await machines(boxs, box);
  const waits = await rowSaying(far, 'mac', /等 mac 上允许/);
  assert.equal(await waits.getByRole('button', { name: '打开它的窗口' }).count(), 0);
  await shoot(far, 'waiting-on-box');

  const page = await machines(macs, mac);
  const notice = rowOf(page, 'box').locator('.machine-confirm');
  await notice.waitFor();
  assert.match(await notice.innerText(), /box 可以通过这台电脑建立的连接使用本机，你允许后才会生效[\s\S]*完全控制/);
  await shoot(page, 'confirm-on-mac');
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, 'fits a phone');
  assert.equal(await notice.evaluate(at => at.scrollWidth <= at.clientWidth), true, 'so does the question');
  await page.setViewportSize({ width: 1600, height: 1000 });
  await notice.getByRole('button', { name: '允许' }).click();
  await notice.waitFor({ state: 'detached' });
  await shoot(page, 'allowed-on-mac');
  assert.equal((await peer(macs, 'box')).grant, 'control', 'the same grant as before');

  const row = await rowSaying(far, 'mac', /通过它建立的连接 · .*可访问/);
  assert.equal((await peer(boxs, 'mac')).via, 'borrowed');
  assert.doesNotMatch(await row.innerText(), /https?:|127\.0\.0\.1|localhost/, 'no address beside it');
  assert.equal(await row.getByRole('button', { name: '打开它的窗口' }).count(), 0);
  assert.match(await row.innerText(), /浏览器连不到这台电脑，请在这里打开它的会话/);
  await shoot(far, 'borrowed-on-box');
});

for (const [name, workspace, via] of [['mac', 'Shop', 'borrowed'], ['studio', 'Films', 'other']])
  test(`a session is started on ${name} from here, and a file it names is read (${via})`, async () => {
    await until(async () => (await peer(boxs, name)).online, 30000, `${name} to be reached`);
    assert.equal((await peer(boxs, name)).via === 'borrowed', via === 'borrowed');
    const theirs = name === 'mac' ? macs : directs, gateway = name === 'mac' ? mac : direct;
    const page = await boxs.newPage();
    await page.goto(box.base + '/');
    await page.locator(`.other-machine[data-machine="${name}"] .other-machine-new`).click();
    const dialog = page.getByRole('dialog', { name: `在 ${name} 上新建会话` });
    await dialog.waitFor();
    assert.match(await dialog.innerText(), new RegExp(`工作区「${workspace}」`));
    await dialog.getByText('Claude Code', { exact: true }).click();
    await dialog.locator('input[required]').fill(`made from box on ${name}`);
    await dialog.getByText('隔离任务', { exact: true }).click();
    await until(async () => (await dialog.locator('.session-place-fields select').innerText()).includes('main'), 10000, 'its branches');
    // Closing a window here discards nothing there, so none that promises it is offered.
    assert.equal(await dialog.getByText('临时窗口', { exact: true }).count(), 0);
    if (name === 'mac') await shoot(page, 'new-session-there');
    await dialog.getByText('当前目录', { exact: true }).click();
    await dialog.locator('.endpoint-picker-list label').first().click();
    const [asked] = await Promise.all([
      page.waitForRequest(request => request.method() === 'POST' && /\/workspaces\/[^/]+\/sessions$/.test(new URL(request.url()).pathname)),
      dialog.locator('button[type=submit]').click(),
    ]);
    assert.ok(!('ephemeral' in asked.postDataJSON()), 'nor asked for');
    await dialog.waitFor({ state: 'detached' });

    const pane = page.locator(`.remote-pane[data-machine="${name}"]`).filter({ visible: true });
    const input = pane.locator('textarea[data-pane-input]');
    await input.waitFor({ timeout: 20000 });
    const made = (await theirs.api('/sessions')).find(session => session.title === `made from box on ${name}`);
    assert.ok(made, 'it is on that machine');
    assert.equal(made.ephemeral, false);
    assert.equal((await boxs.api('/sessions')).some(session => session.title === made.title), false);

    await input.fill('Look at `src/main.rs:2`');
    await input.press('Enter');
    const ref = pane.locator('.chat-file-ref', { hasText: 'main.rs' }).first();
    await ref.click();
    const file = page.locator('.host-file');
    await file.locator('.host-file-line').first().waitFor();
    assert.match(await file.innerText(), new RegExp(`kept on ${workspace}`));
    assert.match(await file.locator('.host-file-badge').innerText(), new RegExp(`只读 · 在 ${name} 上`));
    if (name === 'mac') await shoot(page, 'file-there');
    await page.keyboard.press('Escape');
    await file.waitFor({ state: 'detached' });

    // What an older version there says to a file.
    await page.route(/\/api\/machines\/[^/]+\/(workspaces\/[^/]+\/file|host\/)/, route => route.fulfill({ status: 403, json: { error: 'That is not part of a session' } }));
    await ref.click();
    await until(async () => /版本太旧/.test(await page.locator('.host-file').innerText()), 5000, 'why it is not shown');
    assert.ok(gateway);
  });

test('let only look, its sessions say how to be allowed more; away, that it comes back by itself', async () => {
  const { id } = await peer(macs, 'box');
  await macs.api(`/peers/${id}`, { grant: 'view' }, 'PUT');
  await until(async () => { const it = await peer(boxs, 'mac'); return it.online && it.granted === 'view'; }, 30000, 'the lower grant');
  const page = await boxs.newPage();
  await page.goto(box.base + '/');
  const side = page.locator('.other-machine[data-machine="mac"]');
  await side.locator('.other-machine-viewonly').waitFor();
  assert.equal(await side.locator('.other-machine-new').count(), 0);
  const opened = [];
  page.on('request', request => { if (/\/open$/.test(request.url())) opened.push(request.url()); });
  // Marked as disabled, and it says why when pressed.
  await side.locator('.other-machine-session').first().click({ force: true });
  await page.getByText(/请在 mac 的「设置 → 机器」里给本机「完全控制」/).nth(1).waitFor();
  assert.deepEqual(opened, [], 'its window is not asked for');
  await page.close();

  await macs.api(`/peers/${id}`, { grant: 'control' }, 'PUT');
  await until(async () => (await peer(boxs, 'mac')).granted === 'control', 30000, 'the grant back');
  await mac.down();
  const far = await machines(boxs, box);
  const row = await rowSaying(far, 'mac', /联系不上 mac，恢复后会自动重连/);
  assert.doesNotMatch(await row.innerText(), /没有本机可以访问的地址/);
  await shoot(far, 'away-on-box');
  await mac.up();
  await rowSaying(far, 'mac', /通过它建立的连接 · .*可访问/);
});
