// Two machines paired over this machine's real LAN address, the one adding
// with Tailscale on as well: the other shows and uses the LAN address, not the
// tailnet one it was told first. Tailscale is a stand-in that says yes to
// everything, so its name leads nowhere: only the LAN can work here.
import { after, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { chmod, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { networkInterfaces, tmpdir } from 'node:os';
import { join } from 'node:path';
import { openBrowser, startGateway, until } from './harness.mjs';

const lan = Object.values(networkInterfaces())
  .flat()
  .find(a => a.family === 'IPv4' && !a.internal && a.netmask !== '255.255.255.255' && /^(10|192\.168|172\.(1[6-9]|2\d|3[01]))\./.test(a.address))?.address;
const skip = lan ? false : 'this machine is on no LAN';
const shots = process.env.TENDLY_E2E_SHOTS;

let bin, here, there, mine, theirs;
/** A `tailscale` that is signed in as `name` and serves whatever it is asked to. */
async function tailscale(name) {
  const file = join(bin, `tailscale-${name}`);
  const status = { BackendState: 'Running', Self: { DNSName: `${name}.tail0.ts.net.`, UserID: 1, TailscaleIPs: ['127.0.0.1'] }, User: { 1: { LoginName: 'e2e@example.invalid' } }, CertDomains: [`${name}.tail0.ts.net`], Peer: {} };
  await writeFile(file, `#!/bin/sh\ncase "$1" in status) echo '${JSON.stringify(status)}';; *) echo '{}';; esac\n`);
  await chmod(file, 0o755);
  return { TENDLY_TAILSCALE: '1', TENDLY_TAILSCALE_BIN: file };
}
const off = { TENDLY_TAILSCALE: '', TENDLY_TAILSCALE_BIN: '/nonexistent/tailscale' };
const machine = (name, listen, more) => base => ({ TENDLY_INSTANCE_LABEL: name, TENDLY_PUBLIC_URL: '', TENDLY_ADDR: `${listen}:${new URL(base).port}`, ...more });

before(async () => {
  if (skip) return;
  bin = await mkdtemp(join(tmpdir(), 'tendly-tailscale-'));
  [here, there] = await Promise.all([
    // Opened as localhost, as its own person does.
    startGateway({ env: machine('mac-here', '0.0.0.0', await tailscale('mac-here')) }),
    startGateway({ host: lan, env: machine('box-there', '0.0.0.0', off) }),
  ]);
  [mine, theirs] = await Promise.all([openBrowser(here), openBrowser(there)]);
  await until(async () => (await mine.api('/tailnet')).phase === 'live', 10000, 'the stand-in tailnet');
});
after(async () => {
  await mine?.close(); await theirs?.close();
  await here?.stop(); await there?.stop();
  if (bin) await rm(bin, { recursive: true, force: true });
});

async function machinesPage(browser, gateway) {
  const page = await browser.newPage();
  await page.goto(gateway.base + '/settings/machines');
  await page.locator('.machine-card .machine-hint, .machine-row').first().waitFor();
  return page;
}
/** `at` is what the picture is of, when it is further down the page. */
async function shoot(page, name, at) {
  if (!shots) return;
  await at?.evaluate(element => element.scrollIntoView({ block: 'end' }));
  await page.waitForTimeout(600);
  await page.screenshot({ path: join(shots, `${name}-desktop.png`) });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(300);
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, `${name}: fits 390`);
  await at?.evaluate(element => element.scrollIntoView({ block: 'end' }));
  await page.waitForTimeout(200);
  await page.screenshot({ path: join(shots, `${name}-390.png`) });
  await page.setViewportSize({ width: 1600, height: 1000 });
}

test('paired over the LAN, the other machine shows and uses the LAN address, not the tailnet one', { skip }, async () => {
  const { link } = await theirs.api('/peers/invite', { grant: 'view', origin: there.base });
  assert.ok(link.startsWith(there.base), 'a page opened over the LAN makes a LAN link');
  const page = await machinesPage(mine, here);
  await page.locator('.pair-address input').fill(link);
  await page.locator('.pair-go').click();
  await page.locator('.machine-row').waitFor();

  const back = await machinesPage(theirs, there);
  const row = back.locator('.machine-row');
  await row.waitFor();
  await until(async () => {
    await back.locator('.machine-refresh').click();
    await back.waitForTimeout(300);
    // Over the connection it makes at first, until its address here has proved itself.
    return /内网 .*可访问/.test(await row.innerText());
  }, 20000, 'the machine that added this one to be reached at its address').catch(() => {});
  await shoot(back, 'paired-lan');
  const said = await row.innerText();
  assert.match(said, new RegExp(`内网 ${lan.replaceAll('.', '\\.')}`), said);
  assert.doesNotMatch(said, /ts\.net/);

  // Changing what it may do leaves the address and what it is together.
  const saved = back.waitForResponse(r => r.request().method() === 'PUT');
  await row.locator('.machine-grants select').selectOption('spawn');
  await saved;
  await back.waitForTimeout(200);
  assert.match(await row.innerText(), new RegExp(`内网 ${lan.replaceAll('.', '\\.')}`));
  assert.doesNotMatch(await row.innerText(), /ts\.net/);
});

test('where the browser does not get to the LAN address, its window opens over Tailscale', { skip }, async () => {
  const [peer] = (await mine.api('/peers')).peers;
  await mine.api(`/peers/${peer.id}`, { grant: 'control' }, 'PUT');
  const page = await machinesPage(theirs, there);
  const row = await rowSaying(page, 'mac-here', /经 Tailscale 打开/);
  await shoot(page, 'open-over-tailscale');
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(await row.locator('.machine-name small').evaluate(at => at.scrollWidth <= at.clientWidth), true, 'the address is readable on a phone');
  await page.setViewportSize({ width: 1600, height: 1000 });
  const onLan = `http://${lan}:${new URL(here.base).port}/`, onTailnet = 'https://mac-here.tail0.ts.net/';
  // The two machines share the LAN; this browser gets nothing from that port.
  const context = page.context();
  await context.route(url => url.href.startsWith(onLan), route => route.abort('connectionrefused'));
  await context.route(url => url.href.startsWith(onTailnet), route => route.fulfill({ contentType: 'text/html', body: 'its window' }));
  const press = async button => {
    const [asked, tab] = await Promise.all([page.waitForResponse(/\/open$/), context.waitForEvent('page'), button.click()]);
    return { url: (await asked.json()).url, tab };
  };
  const first = await press(row.getByRole('button', { name: '打开它的窗口' }));
  assert.ok(first.url.startsWith(onLan), 'the LAN goes first');
  await first.tab.waitForTimeout(500);
  assert.doesNotMatch(await first.tab.locator('body').innerText().catch(() => ''), /its window/);
  const second = await press(row.locator('[data-over-tailnet]'));
  await second.tab.waitForURL(url => url.href.startsWith(onTailnet));
  assert.equal(await second.tab.locator('body').innerText(), 'its window');
  // The ticket is one of its own, good still, and once.
  const ticket = second.url.split('#tendly-ticket=')[1];
  assert.notEqual(ticket, first.url.split('#tendly-ticket=')[1]);
  const signIn = () => fetch(here.base + '/api/auth', { method: 'POST', headers: { 'content-type': 'application/json', 'x-tendly-client': 'web' }, body: JSON.stringify({ ticket }) });
  assert.deepEqual([(await signIn()).status, (await signIn()).status], [200, 401]);
  await Promise.all([first.tab.close(), second.tab.close()]);
});

/** The row of `name` on `page`, once it says `said`. */
async function rowSaying(page, name, said) {
  const row = page.locator('.machine-row').filter({ has: page.locator('.machine-name strong', { hasText: name }) });
  await row.waitFor();
  await until(async () => {
    await page.locator('.machine-refresh').click();
    await page.waitForTimeout(300);
    return said.test(await row.innerText());
  }, 15000, `${name} to say ${said}`);
  return row;
}

test('with Tailscale off, a page open at localhost still pairs both ways over the LAN', { skip }, async () => {
  const plain = await startGateway({ env: machine('mac-plain', '0.0.0.0', off) });
  const browser = await openBrowser(plain);
  try {
    const { link } = await theirs.api('/peers/invite', { grant: 'view', origin: there.base });
    const page = await machinesPage(browser, plain);
    await page.locator('.pair-address input').fill(link);
    await page.locator('.pair-go').waitFor();
    // Off this LAN nothing here can be reached; on it, it can.
    const note = page.locator('.pair-one-way'), address = page.locator('.pair-address input');
    for (const away of ['https://8.8.8.8', 'http://100.64.0.9:28789']) {
      await address.fill(`${away}/#tendly-pair=AB12CD34EF56`);
      await note.waitFor();
      const asked = page.waitForResponse(/\/api\/peers\/back$/);
      await address.fill(link);
      await asked;
      await note.waitFor({ state: 'detached' });
    }
    assert.equal(await note.count(), 0, 'nothing to warn of');
    await page.locator('.pair-go').click();
    await page.locator('.machine-row').waitFor();
    const back = await machinesPage(theirs, there);
    const row = await rowSaying(back, 'mac-plain', /可访问/);
    assert.match(await row.innerText(), new RegExp(`内网 ${lan.replaceAll('.', '\\.')}`));
  } finally { await browser.close(); await plain.stop(); }
});

test('listening on this machine alone, it says the other uses the connection made here, and that works once paired', { skip }, async () => {
  const alone = await startGateway({ env: machine('mac-alone', '127.0.0.1', off) });
  const browser = await openBrowser(alone);
  try {
    const { link } = await theirs.api('/peers/invite', { grant: 'view', origin: there.base });
    const page = await machinesPage(browser, alone);
    await page.locator('.pair-address input').fill(link);
    const note = page.locator('.pair-one-way');
    await note.waitFor();
    assert.match(await note.innerText(), /连不到这台电脑也没关系[\s\S]*建立的连接/);
    await shoot(page, 'one-way-note');
    await page.locator('.pair-go').click();
    await page.locator('.machine-row').waitFor();
    const back = await machinesPage(theirs, there);
    const row = await rowSaying(back, 'mac-alone', /通过它建立的连接 · .*可访问/);
    assert.equal(await row.getByRole('button', { name: '打开它的窗口' }).count(), 0, 'a browser has no way there');
  } finally { await browser.close(); await alone.stop(); }
});

test('the way in use is what the row says, a tailnet address by its name', { skip }, async () => {
  const page = await theirs.newPage();
  const peer = { id: 'one', name: 'mac-here', url: 'https://mac-here.tail0.ts.net/', via: 'tailnet', grant: 'view', granted: 'view', paired_at: '2026-01-01T00:00:00Z', online: true, version: '0.0.0' };
  await page.route(/\/api\/peers$/, route => route.fulfill({ json: { name: 'box-there', peers: [peer]} }));
  await page.goto(there.base + '/settings/machines');
  const row = page.locator('.machine-row');
  await row.waitFor();
  assert.match(await row.innerText(), /Tailscale mac-here\.tail0\.ts\.net · 0\.0\.0 · 可访问/);
  await shoot(page, 'paired-tailscale');
});

test('pressed before it is known whether pairing goes one way, it waits, says so, and takes another press', { skip }, async () => {
  const alone = await startGateway({ env: machine('mac-early', '127.0.0.1', off) });
  const browser = await openBrowser(alone);
  try {
    const page = await machinesPage(browser, alone);
    const note = page.locator('.pair-one-way'), go = page.locator('.pair-go');
    const address = page.locator('.pair-address input'), code = page.locator('.pair-code input');
    let pairs = 0, answer;
    page.on('request', r => { if (r.method() === 'POST' && /\/api\/peers$/.test(r.url())) pairs++; });
    await page.route(/\/api\/peers\/back$/, async route => { await new Promise(resolve => { answer = resolve; }); await route.continue(); });
    const early = async press => {
      answer = undefined;
      await press();
      await until(() => answer, 5000, 'the question to be asked');
      await page.waitForTimeout(400);
      assert.equal(pairs, 0, 'nothing is sent while it is not known');
      assert.equal(await note.count(), 0);
      answer();
      await note.waitFor();
      await page.waitForTimeout(400);
      assert.equal(pairs, 0, 'nor by the press that brought it up');
    };
    const { link } = await theirs.api('/peers/invite', { grant: 'view', origin: there.base });
    const [base, secret] = link.split('/#tendly-pair=');
    // Typed, and Enter at once.
    await address.fill(base);
    await code.fill(secret);
    await early(() => code.press('Enter'));
    // Another address is another question; and the button.
    await address.fill('http://192.168.0.250:1');
    await note.waitFor({ state: 'detached' });
    await early(() => go.click());
    await address.fill(base);
    await early(() => go.click());
    // Said, it pairs on the next press.
    await go.click();
    await page.locator('.machine-row').waitFor();
    assert.equal(pairs, 1);
  } finally { await browser.close(); await alone.stop(); }
});

test('known to go one way while the Tailscale card stood in front, it is said once the card is gone, before pairing', { skip }, async () => {
  const alone = await startGateway({ env: machine('mac-carded', '127.0.0.1', off) });
  const browser = await openBrowser(alone);
  try {
    const page = await browser.newPage();
    let connected = false, pairs = 0;
    await page.route(/\/api\/peers\/discover$/, route => route.fulfill(connected ? { json: [] } : { status: 409, json: { error: 'The tailnet could not be read: stopped' } }));
    await page.route(/\/api\/peers$/, route => {
      if (route.request().method() !== 'POST') return route.continue();
      pairs++;
      return route.fulfill({ json: { id: 'one', name: 'box', url: 'https://box.tail0.ts.net/', grant: 'view', granted: 'view', paired_at: '2026-01-01T00:00:00Z' } });
    });
    await page.goto(alone.base + '/settings/machines');
    const note = page.locator('.pair-one-way'), card = page.locator('.pair-link > .machine-guide'), go = page.locator('.pair-go');
    const checked = page.waitForResponse(/\/api\/peers\/back$/);
    await page.locator('.pair-address input').fill('https://box.tail0.ts.net/#tendly-pair=AB12CD34EF56');
    await card.waitFor();
    assert.equal((await (await checked).json()).back, false);
    await page.waitForTimeout(200);
    assert.equal(await note.count(), 0, 'the card is what is shown');

    connected = true;
    await card.locator('.primary-button').click();
    await note.waitFor();
    await page.waitForTimeout(400);
    assert.equal(pairs, 0, 'the press on the card came before it was said');
    assert.equal(await card.count(), 0);
    assert.equal(await go.evaluate(button => button === document.activeElement), true);
    await go.click();
    await until(() => pairs === 1, 5000, 'the next press to pair');
  } finally { await browser.close(); await alone.stop(); }
});

/** Makes an invite on the page, and gives the rows of links it shows: what each is for, and the link. */
async function inviteOn(page) {
  const side = page.locator('.machine-invite-side');
  await side.getByRole('button', { name: '生成邀请链接' }).click();
  await side.locator('.machine-links > li').first().waitFor();
  const links = await side.locator('.machine-links > li').evaluateAll(rows => rows.map(row => [row.querySelector('.machine-link-kind')?.textContent.trim(), row.querySelector('code').textContent.trim()]));
  return { side, links, code: (await side.locator('.machine-code').innerText()).trim() };
}
/** Nothing in the invite is wider than the page or its card, at a phone's widths. */
async function fitsPhones(page) {
  for (const width of [320, 390]) {
    await page.setViewportSize({ width, height: 844 });
    await page.waitForTimeout(200);
    const over = await page.evaluate(() => {
      const side = document.querySelector('.machine-invite-side').getBoundingClientRect();
      return document.documentElement.scrollWidth > innerWidth || [...document.querySelectorAll('.machine-invite-side *')].filter(e => !e.closest('code')).some(e => e.getBoundingClientRect().right > side.right + 1);
    });
    assert.equal(over, false, `fits ${width}`);
  }
  await page.setViewportSize({ width: 1600, height: 1000 });
}

test('an invite made at localhost has a LAN and a Tailscale link with one code, each copied by its own button', { skip }, async () => {
  const page = await machinesPage(mine, here);
  const { side, links, code } = await inviteOn(page);
  assert.deepEqual(links.map(([kind]) => kind), ['同一内网', '经 Tailscale']);
  const port = new URL(here.base).port;
  assert.match(links[0][1], new RegExp(`^http://[\\d.]+:${port}/#tendly-pair=${code}$`));
  assert.equal(links[1][1], `https://mac-here.tail0.ts.net/#tendly-pair=${code}`);
  assert.equal(await side.locator('.machine-no-lan').count(), 0);
  await page.evaluate(() => { window.taken = []; Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async text => { window.taken.push(text); } } }); });
  for (const row of await side.locator('.machine-links > li').all()) await row.getByRole('button').click();
  assert.deepEqual(await page.evaluate(() => window.taken), links.map(([, link]) => link));
  await fitsPhones(page);
  await shoot(page, 'invite-links', side);

  // The LAN one works from the other machine.
  for (const known of (await theirs.api('/peers')).peers) if (known.name === 'mac-here') await theirs.api(`/peers/${known.id}`, undefined, 'DELETE');
  const paired = await theirs.api('/peers', { address: links[0][1], grant: 'view' });
  assert.equal(paired.name, 'mac-here');
  await theirs.api(`/peers/${paired.id}`, undefined, 'DELETE');
});

test('on Tailscale alone, the invite says why it has no LAN link, and the list that the other comes back over Tailscale', { skip }, async () => {
  const alone = await startGateway({ env: machine('mac-quiet', '127.0.0.1', await tailscale('mac-quiet')) });
  const browser = await openBrowser(alone);
  try {
    await until(async () => (await browser.api('/tailnet')).phase === 'live', 10000, 'the stand-in tailnet');
    const page = await machinesPage(browser, alone);
    const { side, links } = await inviteOn(page);
    assert.deepEqual(links.map(([kind]) => kind), ['经 Tailscale']);
    assert.match(await side.locator('.machine-no-lan').innerText(), /只监听本机[\s\S]*lan = true[\s\S]*系统终端[\s\S]*tendly restart[\s\S]*tendly --lan[\s\S]*会话/);
    await fitsPhones(page);
    await shoot(page, 'invite-tailscale-only', side);

    const { link } = await theirs.api('/peers/invite', { grant: 'view', origin: there.base });
    await page.locator('.pair-address input').fill(link);
    await page.locator('.pair-go').click();
    const row = await rowSaying(page, 'box-there', /可访问/);
    assert.match(await row.innerText(), /对方会经 Tailscale 或这台电脑建立的连接使用它/);
    await page.evaluate(() => document.querySelector('.machine-row').scrollIntoView({ block: 'center' }));
    await shoot(page, 'list-back-by-tailscale');
  } finally { await browser.close(); await alone.stop(); }
});

test('a machine reached over Tailscale has the reason on its row only when it gave one', { skip }, async () => {
  const page = await theirs.newPage();
  // Its tailnet name leads nowhere here, so the answer is a stand-in.
  const peer = (id, more) => ({ id, name: id, url: `https://${id}.tail0.ts.net/`, via: 'tailnet', grant: 'view', granted: 'view', paired_at: '2026-01-01T00:00:00Z', online: true, version: '0.0.0', ...more });
  await page.route(/\/api\/peers$/, route => route.fulfill({ json: { name: 'box-there', peers: [peer('mac-quiet', { loopback_only: true, back_by_tailnet: false }), peer('mac-older', {})] } }));
  await page.goto(there.base + '/settings/machines');
  const row = name => page.locator('.machine-row').filter({ hasText: name });
  await row('mac-quiet').waitFor();
  assert.match(await row('mac-quiet').innerText(), /它只监听本机，内网连不到/);
  assert.equal(await row('mac-older').locator('.machine-route').count(), 0);
  await shoot(page, 'list-listens-on-itself');
});
