// The thinking-depth slider: the thumb stays where it was let go until the
// client has answered, and its first stop really takes a session's depth away.
import { after, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { chmod, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { openBrowser, paneFor, setLayout, startGateway, until } from './harness.mjs';

const LEVELS = ['low', 'medium', 'high', 'xhigh', 'max'];
let gateway, browser, workspace, dir, endpoints = 0;
before(async () => {
  // The Claude Code fixture, with depths on its default model, slow to settle
  // a setting, and keeping `xhigh` out.
  dir = await mkdtemp(join(tmpdir(), 'tendly-e2e-effort-'));
  const client = join(dir, 'claude-cli.mjs');
  const source = await readFile(resolve(import.meta.dirname, '../../tests/fixtures/claude-cli.mjs'), 'utf8');
  const slow = source
    .replace("displayName:'Default (Sonnet)'", `displayName:'Default (Sonnet)',supportsEffort:true,supportedEffortLevels:${JSON.stringify(LEVELS)}`)
    .replace("effort=level;\n      success(message);", "effort=level;\n      setTimeout(()=>success(message),400);");
  assert.equal(slow.split('setTimeout(()=>success(message),400)').length, 2);
  await writeFile(client, slow); await chmod(client, 0o755);
  gateway = await startGateway({ env: () => ({ TENDLY_CLAUDE_BIN: client, FIXTURE_REFUSED_EFFORT: 'xhigh' }) });
  browser = await openBrowser(gateway, { width: 1400, height: 900 });
  workspace = await browser.api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
});
after(async () => { await browser?.close(); await gateway?.stop(); if (dir) await rm(dir, { recursive: true, force: true }); });

const profile = (extra = {}) => browser.api('/endpoint-profiles', { name: `fixture ${++endpoints}`, provider: 'claude_code', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: String(endpoints) } }, ...extra });
async function openSession(endpoint = {}) {
  const session = await browser.api(`/workspaces/${workspace.id}/sessions`, { provider: 'claude_code', title: 'depth', effort: 'low', endpoint_profile_id: (await profile(endpoint)).id, interaction_mode: 'structured' });
  return { session, layout: paneFor('chat', session), pane: '[data-pane-id="chat"]' };
}
async function openBrain() {
  const session = await browser.api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: (await profile()).id });
  return { session, layout: { type: 'pane', id: 'brain', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: session.id } }, pane: '.orch-chat' };
}
/** What the session keeps for its next launch. */
const kept = async id => { const { effort, effort_default } = (await browser.api(`/sessions/${id}`)).endpoint_snapshot; return [effort ?? null, effort_default ?? false]; };
const settings = async id => (await browser.api(`/sessions/${id}/conversation`)).events.filter(event => event.type === 'settings').at(-1);

/** What the clients were started with and told. */
const clients = async () => (await readFile(join(gateway.home, 'clients.log'), 'utf8')).trim().split('\n').map(line => JSON.parse(line));

async function show({ session, layout, pane: selector }, level) {
  await browser.api(`/sessions/${session.id}/start`, {});
  if (level) {
    await browser.api(`/sessions/${session.id}/conversation/model`, { effort: level });
    await until(async () => (await settings(session.id))?.effort === level, 5000, `the session at ${level}`);
  }
  await setLayout(browser.api, layout);
  const page = await browser.newPage();
  const asked = [];
  await page.route(/\/conversation\/model$/, async route => { asked.push(route.request().postDataJSON().effort); await new Promise(done => setTimeout(done, 150)); await route.continue(); });
  await page.goto(gateway.base);
  return { page, asked, ...(await openChip(page, selector)) };
}
async function openChip(page, selector) {
  const menu = page.locator(`${selector} .chat-effort[data-locked="false"]`);
  await still(menu.locator('summary'));
  await menu.locator('summary').click();
  const input = menu.locator('input[type=range]');
  await input.waitFor();
  // The panel is placed and the pane has settled.
  await page.waitForTimeout(400);
  return { menu, input, slider: await geometry(input) };
}
/** The branch and the model are drawn as they arrive and push the depth along: until it has kept its place. */
async function still(chip) {
  let place, since = 0;
  await until(async () => {
    const now = JSON.stringify(await chip.boundingBox());
    if (now !== place) { place = now; since = Date.now(); }
    return Date.now() - since > 700;
  }, 15000, 'the depth to stand still');
}
async function geometry(input) {
  const box = await input.boundingBox(), max = Number(await input.getAttribute('max'));
  return { y: box.y + box.height / 2, x: stop => box.x + 11 + (box.width - 22) * stop / max, now: () => geometry(input) };
}
async function drag(page, opened, stops) {
  // Where it is as it is pressed: what a pane shows can still move the panel, and a press beside it closes it.
  const slider = await opened.now();
  await page.mouse.move(slider.x(stops[0]), slider.y); await page.mouse.down();
  for (const stop of stops.slice(1)) await page.mouse.move(slider.x(stop), slider.y, { steps: 5 });
  await page.mouse.up();
}
/** Records what is drawn, frame by frame, until `stop` is called. */
async function record(page) {
  await page.evaluate(() => {
    const frames = (window.__frames = []);
    const tick = () => {
      const chip = document.querySelector('.chat-effort[open]');
      if (chip) {
        const input = chip.querySelector('input[type=range]'), panel = chip.querySelector('.chip-menu-panel').getBoundingClientRect();
        const opacity = node => Number(getComputedStyle(node).opacity);
        frames.push({
          value: Number(input.value), disabled: input.disabled,
          opacity: Math.min(opacity(chip.querySelector('summary')), opacity(chip.querySelector('.chat-effort-thumb')), opacity(chip.querySelector('.chat-effort-fill'))),
          fill: getComputedStyle(chip.querySelector('.chat-effort-fill')).backgroundColor,
          panel: [panel.left, panel.top, panel.width, panel.height].map(Math.round).join(),
        });
      }
      window.__raf = requestAnimationFrame(tick);
    };
    tick();
  });
  return () => page.evaluate(() => { cancelAnimationFrame(window.__raf); return window.__frames; });
}
const values = frames => frames.map(frame => frame.value).filter((value, index, all) => value !== all[index - 1]);
const only = (frames, key) => [...new Set(frames.map(frame => frame[key]))];
const label = menu => menu.locator('header em').innerText();

for (const [name, open] of [['a session', openSession], ['a super agent', openBrain]]) {
  test(`${name}: the thumb stays where it was let go, and nothing flickers`, async () => {
    const opened = await open(), { session } = opened;
    const { page, asked, slider } = await show(opened, 'low');
    const stop = await record(page);
    await drag(page, slider, [1, 5]);
    await until(async () => (await settings(session.id)).effort === 'max', 5000, 'the depth to be in effect');
    await page.waitForTimeout(400);
    const frames = await stop();
    assert.deepEqual(asked, ['max']);
    assert.deepEqual(values(frames), [1, 2, 3, 4, 5], 'it only ever moves up');
    assert.deepEqual(only(frames, 'disabled'), [false]);
    assert.deepEqual(only(frames, 'opacity'), [1]);
    assert.equal(only(frames, 'fill').length, 1, 'the bar never goes blank');
    assert.equal(only(frames, 'panel').length, 1, 'the panel stands still');
    await page.close();
  });

  test(`${name}: the first stop takes the depth away, across a reload and a restart`, async () => {
    const opened = await open(), { session, pane } = opened;
    // A client restarts into the conversation it has named, which takes a turn.
    await browser.api(`/sessions/${session.id}/start`, {});
    await browser.api(`/sessions/${session.id}/conversation/message`, { id: randomUUID(), content: 'hello', configuration_revision: 0 });
    await until(async () => (await browser.api(`/sessions/${session.id}/conversation`)).events.some(event => event.type === 'turn' && event.status === 'completed'), 10000, 'a turn');
    const { page, asked, slider, menu, input } = await show(opened, 'high');
    await drag(page, slider, [3, 0]);
    assert.equal(await input.inputValue(), '0');
    await until(async () => (await settings(session.id)).effort_default === true, 5000, 'the default to be in effect');
    assert.deepEqual(asked, ['']);
    // This endpoint sets no depth: the client's own, and what that is.
    await until(async () => (await label(menu)) === '客户端默认 · medium', 3000, 'the panel to say so');
    assert.deepEqual(await kept(session.id), [null, true]);
    await page.reload();
    let again = await openChip(page, pane);
    assert.deepEqual([await again.input.inputValue(), await label(again.menu)], ['0', '客户端默认 · medium']);
    const launches = async () => (await clients()).filter(entry => entry.event === 'args').length, before = await launches();
    await browser.api(`/sessions/${session.id}/restart`, {});
    await until(async () => (await launches()) > before, 15000, 'the client to start again');
    await until(async () => (await browser.api(`/sessions/${session.id}/conversation`)).running, 5000, 'it to run');
    await page.reload();
    again = await openChip(page, pane);
    assert.equal(await again.input.inputValue(), '0');
    assert.deepEqual(await kept(session.id), [null, true]);
    const log = await clients();
    assert.deepEqual(log.filter(entry => entry.request?.subtype === 'apply_flag_settings').at(-1).request.settings, { effortLevel: null });
    assert.equal(log.filter(entry => entry.event === 'args').at(-1).args.includes('--effort'), false, 'the new client starts at its own depth');
    await page.close();
  });
}

test('the default is the endpoint’s depth where it sets one', async () => {
  const opened = await openSession({ effort: 'high' }), { session } = opened;
  const { page, slider, menu } = await show(opened);
  await drag(page, slider, [1, 0]);
  await until(async () => (await settings(session.id)).effort_default === true, 5000, 'the default to be in effect');
  await until(async () => (await label(menu)) === '端点默认 · high', 3000, 'the panel to say so');
  assert.equal((await settings(session.id)).effort, 'high');
  assert.deepEqual(await kept(session.id), ['high', true]);
  await page.close();
});

test('a depth the client keeps out goes back, with the reason', async () => {
  const opened = await openSession(), { session } = opened;
  const { page, slider, input } = await show(opened);
  const stop = await record(page);
  await drag(page, slider, [1, 4]);
  const alert = page.locator('.chat-alert').first();
  await alert.waitFor();
  await until(async () => (await input.inputValue()) === '1', 3000, 'the thumb to go back');
  assert.match(await alert.innerText(), /思考深度没有改变/);
  assert.deepEqual(values(await stop()), [1, 2, 3, 4, 1], 'once, and only when it was refused');
  assert.deepEqual(await kept(session.id), ['low', false]);
  // The server’s own refusal, without the client.
  await page.unroute(/\/conversation\/model$/);
  await page.route(/\/conversation\/model$/, route => route.fulfill({ status: 409, contentType: 'application/json', body: '{"error":"Refused by the test"}' }));
  await drag(page, slider, [1, 3]);
  await page.locator('.chat-alert').filter({ hasText: 'Refused by the test' }).first().waitFor();
  assert.equal(await input.inputValue(), '1');
  await page.close();
});

test('dragging again and again, and the arrow keys, end at the last choice', async () => {
  const opened = await openSession(), { session } = opened;
  const { page, asked, slider, input } = await show(opened);
  await drag(page, slider, [1, 3]);
  await drag(page, slider, [3, 5]);
  await drag(page, slider, [5, 2]);
  const stop = await record(page);
  await until(async () => (await settings(session.id)).effort === 'medium', 6000, 'the last choice');
  await page.waitForTimeout(300);
  assert.deepEqual(values(await stop()), [2], 'older answers do not move it');
  assert.deepEqual([asked[0], asked.at(-1)], ['high', 'medium']);
  // The keys go on working while a choice is on its way.
  await input.focus();
  for (const key of ['ArrowRight', 'ArrowRight', 'ArrowLeft', 'ArrowLeft', 'ArrowLeft']) { await page.keyboard.press(key); await page.waitForTimeout(60); }
  assert.equal(await input.inputValue(), '1');
  assert.equal(await input.evaluate(node => node === document.activeElement), true);
  await until(async () => (await settings(session.id)).effort === 'low', 6000, 'the keys’ last choice');
  assert.equal(await input.inputValue(), '1');
  await page.close();
});

for (const [width, height] of [[1400, 900], [390, 844]])
  test(`${width} wide: no depth gives the menu anything to scroll sideways to, and the knob lies on its stop`, async () => {
    const opened = await openSession(), { session } = opened;
    await browser.api(`/sessions/${session.id}/start`, {});
    await setLayout(browser.api, opened.layout);
    const page = await browser.newPage();
    await page.setViewportSize({ width, height });
    await page.goto(gateway.base);
    const { input } = await openChip(page, width < 600 ? '' : opened.pane);
    await input.focus();
    await page.keyboard.press('Home');
    const max = Number(await input.getAttribute('max')), seen = [];
    for (let stop = 0; stop <= max; stop++) {
      if (stop) await page.keyboard.press('ArrowRight');
      assert.equal(await input.inputValue(), `${stop}`);
      // The ring at the top of its pulse, where it reaches furthest; everything else where it ends up.
      await input.evaluate(async node => {
        await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
        for (const item of node.closest('.chat-effort-slider').getAnimations({ subtree: true }))
          if (item.effect.getComputedTiming().iterations === Infinity) { item.pause(); item.currentTime = item.effect.getComputedTiming().duration / 2; } else item.finish();
      });
      seen.push(await input.evaluate(node => {
        const slider = node.closest('.chat-effort-slider').getBoundingClientRect(), knob = node.parentElement.querySelector('.chat-effort-thumb').getBoundingClientRect();
        const wider = [];
        for (let box = node.parentElement; box && box !== document.body; box = box.parentElement) if (/auto|scroll/.test(getComputedStyle(box).overflowX) && box.scrollWidth > box.clientWidth) wider.push(`${box.className}: ${box.scrollWidth} > ${box.clientWidth}`);
        return { wider, share: (knob.left - slider.left) / (slider.width - knob.height), inside: knob.right <= slider.right + 0.5 };
      }));
    }
    assert.deepEqual(seen.flatMap(at => at.wider), []);
    seen.forEach((at, stop) => { assert.ok(Math.abs(at.share - stop / max) < 0.02, `stop ${stop}: ${at.share}`); assert.ok(at.inside, `stop ${stop} is on the track`); });
    await page.close();
  });

test('a finger drags it too', async () => {
  const opened = await openSession(), { session } = opened;
  await browser.api(`/sessions/${session.id}/start`, {});
  await setLayout(browser.api, opened.layout);
  const context = await browser.browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true, locale: 'zh-CN' });
  await context.addCookies(await browser.context.cookies());
  const page = await context.newPage();
  await page.goto(gateway.base);
  const menu = page.locator('.chat-effort[data-locked="false"]').first();
  await still(menu.locator('summary'));
  await menu.locator('summary').tap();
  const input = menu.locator('input[type=range]');
  await input.waitFor(); await page.waitForTimeout(400);
  // The chip is dim while it is pressed, and a tap's press ends a moment after the finger is up.
  await until(() => menu.locator('summary').evaluate(chip => getComputedStyle(chip).opacity === '1'), 5000, 'the press to be over');
  const slider = await geometry(input), cdp = await context.newCDPSession(page);
  const stop = await record(page);
  const touch = (type, at) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: at === undefined ? [] : [{ x: slider.x(at), y: slider.y }] });
  await touch('touchStart', 1);
  for (let at = 1; at <= 3; at += 0.25) { await touch('touchMove', at); await page.waitForTimeout(16); }
  await touch('touchEnd');
  await until(async () => (await settings(session.id)).effort === 'high', 5000, 'the depth to be in effect');
  await page.waitForTimeout(300);
  const frames = await stop();
  assert.deepEqual(values(frames), [1, 2, 3]);
  assert.deepEqual(only(frames, 'opacity'), [1]);
  assert.equal(only(frames, 'panel').length, 1);
  await context.close();
});

test('a ticket’s depth goes back to the default, and is saved so', async () => {
  const planner = await profile({ effort: 'medium' });
  await browser.context.route(`**/api/endpoint-profiles/${planner.id}/ticket-options`, route => route.fulfill({ json: { models: [{ id: 'sonnet', name: 'Sonnet', efforts: LEVELS }], default_model: 'sonnet', efforts: LEVELS } }));
  // The fixture's endpoint has no account to list models with, which would make it unusable.
  await browser.context.route(`**/api/endpoint-profiles/${planner.id}/models`, route => route.fulfill({ json: { models: [] } }));
  const brain = await browser.api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: planner.id });
  const ticket = { key: 'A', title: 'Depth A', task: 'Check the depth', provider: 'claude_code', endpoint_id: planner.id, deliverable: 'conclusion', workspace: 'E2E', effort: 'high' };
  await browser.api(`/sessions/${brain.id}/conversation/message`, { id: randomUUID(), content: `tendly-call ${JSON.stringify({ name: 'tendly_ticket', arguments: { action: 'plan', title: 'Depth plan', tickets: [ticket] } })}` });
  const planned = async () => (await browser.api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.[0]?.tickets[0];
  await until(planned, 20000, 'the plan');
  assert.equal((await planned()).effort, 'high');
  await setLayout(browser.api, { type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });
  const page = await browser.newPage(), row = page.locator('.plan-row:visible').filter({ hasText: 'Depth A' }).first();
  await page.goto(gateway.base);
  await row.click();
  let { menu, input, slider } = await openChip(page, '#td-configuration');
  assert.equal(await input.inputValue(), '3');
  const stop = await record(page);
  await drag(page, slider, [3, 0]);
  await page.waitForTimeout(400);
  const frames = await stop();
  assert.deepEqual(values(frames), [3, 2, 1, 0]);
  assert.deepEqual(only(frames, 'disabled'), [false]);
  assert.deepEqual(only(frames, 'opacity'), [1]);
  assert.equal(await label(menu), '端点默认 · medium');
  if (process.env.TENDLY_EFFORT_SHOTS) await page.screenshot({ path: join(process.env.TENDLY_EFFORT_SHOTS, 'ticket-default.png') });
  await page.locator('[form=td-configuration]').click();
  await until(async () => !(await planned()).effort, 5000, 'the ticket to be saved');
  await page.reload();
  await row.click();
  ({ menu, input } = await openChip(page, '#td-configuration'));
  assert.equal(await input.inputValue(), '0');
  await page.close();
});
