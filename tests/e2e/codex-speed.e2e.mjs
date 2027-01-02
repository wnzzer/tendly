// All processes, ports, client logs and accounts belong to this test.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { openBrowser, paneFor, setLayout, startGateway, until } from './harness.mjs';
import { openPanel, openTicket, startRig } from './remote-rig.mjs';

async function setup(t, env = {}) {
  const gateway = await startGateway({ env: () => ({ TENDLY_SECRET_OWN: 'fixture-only', ...env }) });
  t.after(() => gateway.stop());
  const browser = await openBrowser(gateway);
  t.after(() => browser.close());
  const { api } = browser;
  const workspace = await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const profile = (provider, name) => api('/endpoint-profiles', {
    provider, name, environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } },
  });
  const codex = await profile('codex', 'Codex fixture');
  const say = (id, content) => api(`/sessions/${id}/conversation/message`, { id: randomUUID(), content });
  const speed = id => api(`/sessions/${id}/conversation/speed`);
  const log = async () => (await readFile(join(gateway.home, 'clients.log'), 'utf8')).trim().split('\n').map(JSON.parse);
  const pageFor = async layout => {
    await setLayout(api, layout);
    const page = await browser.newPage();
    page.setDefaultTimeout(12000);
    await page.goto(gateway.base);
    return page;
  };
  const board = id => pageFor({ type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: id } });
  return { api, workspace, codex, profile, say, speed, log, pageFor, board, browser, gateway };
}
/** In a ticket, a choice of two. */
const choice = (control, fast) => control.getByRole('button', { name: fast ? 'Fast' : 'Standard', exact: true });
const selected = (control, fast) => until(async () => (await choice(control, fast).getAttribute('aria-pressed')) === 'true');
/** In a chat, a switch in the panel it shares with the thinking depth. */
const fastSwitch = control => control.getByRole('switch', { name: 'Fast 模式' });
const shows = (control, fast) => until(async () => await fastSwitch(control).count() === 1 && await fastSwitch(control).isChecked() === fast && await fastSwitch(control).getAttribute('aria-busy') === 'false');
const flip = async (control, fast) => { await shows(control, !fast); await control.locator('.chat-fast-row').click(); await shows(control, fast); assert.equal(await control.getAttribute('open'), '', 'the panel stays open'); };
/** Nothing to switch: the model, or the client, is without Fast. */
const without = control => until(async () => await fastSwitch(control).count() === 0);
const shot = async (page, name) => {
  if (process.env.TENDLY_SPEED_SHOTS) await page.screenshot({ path: join(process.env.TENDLY_SPEED_SHOTS, name + '.png') });
};

test('Codex brain snapshots speed per turn, handles refusal and resets on endpoint change', async t => {
  const { api, codex, profile, say, speed, board, log, browser } = await setup(t);
  const brain = await api('/orchestrator/brains', { provider: 'codex', endpoint_profile_id: codex.id });
  const id = brain.id;
  const path = '/sessions/' + id;
  await say(id, 'hold');
  await until(async () => (await speed(id)).sent_fast === false);
  const page = await board(id);
  const control = page.locator('.orch-chat .chat-effort');
  await control.locator('summary').click();
  await shows(control, false);
  await flip(control, true);
  await shows(control, true);
  await control.getByText(/切换将在下一轮生效/).waitFor();
  await shot(page, 'brain-desktop');
  assert.equal((await speed(id)).sent_fast, false);
  await api(path + '/conversation/interrupt', {});
  await until(async () => !(await speed(id)).busy);
  await say(id, 'fast-turn');
  await until(async () => (await speed(id)).sent_fast && !(await speed(id)).busy);
  await api(path + '/stop', {});
  await say(id, 'resumed');
  await until(async () => (await speed(id)).sent_fast && !(await speed(id)).busy);
  await page.reload();
  await page.setViewportSize({width:390,height:844});
  await control.locator('summary').click();
  await shows(control, true);
  await page.locator('.chat-effort .chip-menu-panel').evaluate(el => Promise.all(el.getAnimations().map(a=>a.finished)));
  await shot(page, 'brain-phone');
  const bounds = await control.locator('.chat-fast-row').boundingBox();
  assert.ok(bounds.x >= 0 && bounds.x + bounds.width <= 390);
  await say(id, 'slowfail');
  await until(async () => (await speed(id)).failed);
  await control.getByText(/Fast 请求失败/).last().waitFor();
  await page.locator('.orch-chat .chat-failure').getByText('Codex Fast 请求失败，请检查权限或切回 Standard 后重试。').waitFor();
  await flip(control, false);
  await shows(control, false);
  await say(id, 'standard-turn');
  await until(async () => !(await speed(id)).busy);
  const frames = (await log()).filter(f => f.method === 'turn/start');
  assert.deepEqual(frames.map(f => f.params.serviceTierForTurn), ['default','priority','priority','priority','default']);
  await api(path + '/conversation/model', { model: 'gpt-plain' });
  await until(async () => (await speed(id)).supported === false);
  // A depth can still be asked of this endpoint; there is no Fast to switch.
  await without(control);
  await api(path + '/conversation/model', { model: 'gpt-fixture' });
  await until(async () => (await speed(id)).supported);
  await flip(control, true);
  await shows(control, true);
  const spare = await profile('codex','Spare');
  await api(path + '/configuration', { endpoint_profile_id: spare.id, confirmed: true }, 'PATCH');
  assert.equal((await speed(id)).fast, false);
  assert.deepEqual(browser.errors, []);
});

test('one button has the depth and Fast, worked by keyboard, and a running turn locks only the depth', async t => {
  const { api, workspace, codex, say, speed, pageFor, browser } = await setup(t);
  const chat = await api('/workspaces/' + workspace.id + '/sessions', { provider: 'codex', interaction_mode: 'structured', title: 'One', endpoint_profile_id: codex.id, effort: 'low' });
  await say(chat.id, 'hello');
  await until(async () => (await speed(chat.id)).sent_fast === false && !(await speed(chat.id)).busy);
  const page = await pageFor(paneFor('one', chat));
  const control = page.locator('.chat-effort[data-locked="false"]'), button = control.locator('summary'), depth = control.getByRole('slider', { name: '思考深度' });
  const said = name => until(async () => name.test(await button.getAttribute('aria-label')), 8000, String(name));
  const focused = at => until(() => at.evaluate(node => node === document.activeElement), 3000, 'the focus');
  await said(/^思考深度 · low · Fast 已关闭$/);
  assert.equal(await page.locator('.chat-chip-strip [data-icon=bolt]:visible').count(), 0);
  await button.focus();
  await page.keyboard.press('Enter');
  await page.keyboard.press('Tab');
  await focused(depth);
  await page.keyboard.press('Tab');
  await focused(fastSwitch(control));
  await page.keyboard.press('Space');
  await shows(control, true);
  await focused(fastSwitch(control));
  assert.equal(await depth.inputValue(), '1', 'the depth is as it was');
  await said(/^思考深度 · low · Fast 已开启$/);
  await page.keyboard.press('Shift+Tab');
  await page.keyboard.press('ArrowRight');
  await said(/^思考深度 · high · Fast 已开启$/);
  assert.equal((await speed(chat.id)).fast, true, 'and Fast as it was');
  await page.keyboard.press('Escape');
  await focused(button);
  assert.equal(await control.getAttribute('open'), null);
  await button.locator('.chat-fast-mark').waitFor();
  await say(chat.id, 'hold');
  await until(async () => (await speed(chat.id)).busy);
  await button.click();
  await until(() => depth.isDisabled());
  const place = () => fastSwitch(control).evaluate(node => Math.round(node.getBoundingClientRect().y));
  await control.getByText(/本轮已请求 Fast。 切换将在下一轮生效。/).waitFor();
  const before = await place();
  await flip(control, false);
  assert.equal(await place(), before, 'the switch stays under the pointer');
  assert.equal((await speed(chat.id)).sent_fast, true);
  await api(`/sessions/${chat.id}/conversation/interrupt`, {});
  // Narrow, the button is its marks, and the bolt is still one of them.
  await until(async () => !(await speed(chat.id)).busy);
  await flip(control, true);
  await page.keyboard.press('Escape');
  await page.setViewportSize({ width: 320, height: 640 });
  await button.locator('.chat-fast-mark').waitFor();
  // Its own size: pressed, or coming in, it is drawn smaller for a moment.
  const size = await button.evaluate(node => [node.offsetWidth, node.offsetHeight]);
  assert.ok(size[0] >= 40 && size[1] >= 38, String(size));
  assert.deepEqual(browser.errors, []);
});

test('ticket plan, editor and worker share a choice, isolated from other tickets and ordinary chats', async t => {
  const { api, workspace, codex, profile, say, speed, board, pageFor, log, browser } = await setup(t);
  const claude = await profile('claude_code','Planner');
  // The planner fixture has no account or HTTP models endpoint.
  await browser.context.route('**/api/endpoint-profiles/' + claude.id + '/models', route => route.fulfill({json:{models:[]}}));
  const brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: claude.id });
  const spec = key => ({ key, title: 'Speed ' + key, task: 'Check speed', provider: 'codex', endpoint_id: codex.id, deliverable: 'conclusion', workspace: 'E2E' });
  await say(brain.id, 'tendly-call ' + JSON.stringify({name:'tendly_ticket',arguments:{action:'plan',title:'Speed plan',tickets:[{...spec('A'),codex_fast:true},spec('B')]}}));
  let requirement;
  await until(async () => (requirement = (await api('/orchestrator/requirements?brain_session_id=' + brain.id)).requirements?.[0]), 15000, 'plan').catch(async e => {
    t.diagnostic(JSON.stringify((await api('/sessions/' + brain.id + '/conversation')).events.filter(e=>e.role==='assistant').map(e=>e.text)));
    throw e;
  });
  const path = '/orchestrator/requirements/' + (requirement.requirement?.id ?? requirement.id);
  const tickets = async () => (await api(path)).tickets;
  const page = await board(brain.id);
  const draft = page.locator('.plan-row:visible').filter({hasText:'Speed A'}).first();
  await draft.click();
  const editor = page.locator('.ticket-speed');
  await selected(editor, true);
  await choice(editor, false).click();
  await page.locator('[form=td-configuration]').click();
  await until(async () => !(await tickets())[0].codex_fast);
  await draft.click();
  await choice(editor,true).click();
  await shot(page, 'draft');
  await page.locator('[form=td-configuration]').click();
  await until(async () => (await tickets())[0].codex_fast);
  await api(path + '/approve',null);
  await until(async () => (await tickets()).every(t=>t.session_id && t.activity==='idle'),30000,'workers');
  const [a,b] = await tickets();
  assert.equal((await speed(a.session_id)).sent_fast,true);
  assert.equal((await speed(b.session_id)).sent_fast,false);
  assert.ok((await log()).some(frame=>frame.method==='turn/start' && frame.params.serviceTierForTurn==='priority' && frame.params.input[0].text.includes('Speed A')));
  await page.locator(`[data-ticket="${a.id}"] .openable`).click();
  await selected(editor,true);
  await shot(page, 'worker-ticket');
  const phone = await browser.newPage();
  phone.setDefaultTimeout(10000);
  await phone.setViewportSize({width:390,height:844});
  await phone.goto(page.url());
  await phone.locator('.orch-sheet-row').click();
  await phone.locator(`[data-ticket="${a.id}"] .openable`).click();
  const narrowEditor = phone.locator('.ticket-speed');
  await selected(narrowEditor, true);
  await narrowEditor.scrollIntoViewIfNeeded();
  await shot(phone, 'ticket-phone');
  const bounds = await narrowEditor.boundingBox();
  assert.ok(bounds.x >= 0 && bounds.x + bounds.width <= 390);
  await phone.close();
  const worker = await pageFor(paneFor('worker',await api('/sessions/' + a.session_id)));
  const control = worker.locator('.chat-effort');
  await control.locator('summary').click();
  await shows(control, true);
  await say(a.session_id, 'hold');
  await until(async () => (await speed(a.session_id)).busy);
  await choice(editor,false).click();
  await editor.getByText(/切换将在下一轮生效/).waitFor();
  await api('/sessions/' + a.session_id + '/conversation/interrupt',{});
  await until(async () => !(await speed(a.session_id)).busy);

  await shows(control, false);
  await flip(control, true);
  await selected(editor,true);
  assert.equal((await tickets())[0].codex_fast,true);
  const chat = await api('/workspaces/' + workspace.id + '/sessions',{ provider:'codex', interaction_mode:'structured', title:'Isolated', endpoint_profile_id:codex.id });
  await say(chat.id,'another session');
  await until(async () => (await speed(chat.id)).sent_fast === false);
  const ordinary = await pageFor(paneFor('ordinary',chat));
  const separate = ordinary.locator('.chat-effort');
  await separate.locator('summary').click();
  await shows(separate, false);
  await flip(separate, true);
  await shows(separate, true);
  await flip(control, false);
  await selected(editor,false);
  assert.equal((await speed(chat.id)).fast,true);
  assert.equal((await speed(b.session_id)).fast,false);
  await choice(editor,true).click();
  await selected(editor,true);
  const restart = '/orchestrator/tickets/' + a.id + '/restart';
  await api(restart,{});
  const replacement = (await tickets())[0].session_id;
  assert.notEqual(replacement,a.session_id);
  await until(async () => (await speed(replacement)).sent_fast === true);
  assert.equal((await speed(a.session_id)).fast,false);
  await until(async () => !(await speed(replacement)).busy);
  const spare = await profile('codex','Spare worker');
  await api(restart,{endpoint_id:spare.id});
  const moved = (await tickets())[0];
  assert.equal(moved.codex_fast,false);
  await until(async () => (await speed(moved.session_id)).sent_fast === false);
  assert.deepEqual(browser.errors, []);
});

/** A Codex profile with an address and key of its own, and a standard list: `gpt-fixture` without a word on tiers, `gpt-plain` with tiers but no Fast. */
async function ownEndpoint(t, api) {
  const list = { object: 'list', data: [{ id: 'gpt-fixture', object: 'model' }, { id: 'gpt-plain', serviceTiers: [{ id: 'flex', name: 'Flex' }] }, { id: 'private-model', object: 'model' }] };
  const endpoint = createServer((_, response) => response.setHeader('content-type', 'application/json').end(JSON.stringify(list)));
  await new Promise(done => endpoint.listen(0, '127.0.0.1', done));
  t.after(() => endpoint.close());
  return api('/endpoint-profiles', { provider: 'codex', name: 'Own endpoint', endpoint_url: `http://127.0.0.1:${endpoint.address().port}/v1`, secret_ref: 'env:TENDLY_SECRET_OWN', model: 'gpt-fixture' });
}

test('a ticket on an API endpoint silent on Fast can be given it, and starts with it', async t => {
  const { api, profile, say, speed, board, browser } = await setup(t);
  const own = await ownEndpoint(t, api);
  const claude = await profile('claude_code', 'Planner');
  await browser.context.route('**/api/endpoint-profiles/' + claude.id + '/models', route => route.fulfill({ json: { models: [] } }));
  const brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: claude.id });
  await say(brain.id, 'tendly-call ' + JSON.stringify({ name: 'tendly_ticket', arguments: { action: 'plan', title: 'Own plan', tickets: [{ key: 'A', title: 'Speed A', task: 'Check speed', provider: 'codex', endpoint_id: own.id, deliverable: 'conclusion', workspace: 'E2E' }] } }));
  let requirement;
  await until(async () => (requirement = (await api('/orchestrator/requirements?brain_session_id=' + brain.id)).requirements?.[0]), 15000, 'plan');
  const path = '/orchestrator/requirements/' + (requirement.requirement?.id ?? requirement.id);
  const ticket = async () => (await api(path)).tickets[0];
  assert.equal((await ticket()).codex_fast, false);
  const page = await board(brain.id);
  await page.locator('.plan-row:visible').filter({ hasText: 'Speed A' }).first().click();
  const editor = page.locator('.ticket-speed');
  await selected(editor, false);
  await editor.getByText('这个接口没有说明是否支持 Fast，由接口决定是否生效。').waitFor();
  // A model Codex does not know: Fast would be left out, so it cannot be chosen.
  const pickModel = async name => {
    await page.locator('#td-configuration .chat-model summary').click();
    await page.locator('#td-configuration .chat-model').getByText(name, { exact: true }).last().click();
  };
  await pickModel('private-model');
  await editor.getByText(/Codex 不认识这个模型，Fast 不会发出。/).waitFor();
  assert.ok(await choice(editor, true).isDisabled());
  await shot(page, 'unknown-ticket');
  await pickModel('gpt-fixture');
  await choice(editor, true).click();
  await selected(editor, true);
  await shot(page, 'own-ticket');
  await page.locator('[form=td-configuration]').click();
  await until(async () => (await ticket()).codex_fast);
  await api(path + '/approve', null);
  await until(async () => (await ticket()).session_id, 30000, 'worker');
  await until(async () => (await speed((await ticket()).session_id)).sent_fast === true, 20000, 'Fast turn');
  assert.deepEqual(browser.errors, []);
});

test('an API endpoint silent on Fast leaves it to the person, and one that rules it out does not', async t => {
  const { api, workspace, say, speed, pageFor, log, browser } = await setup(t);
  const profile = await ownEndpoint(t, api);
  const chat = await api('/workspaces/' + workspace.id + '/sessions', { provider: 'codex', interaction_mode: 'structured', title: 'Own', endpoint_profile_id: profile.id });
  const page = await pageFor(paneFor('own', chat));
  const control = page.locator('.chat-effort');
  const unstated = control.getByText('这个接口没有说明是否支持 Fast，由接口决定是否生效。');
  // Not running yet: Standard, with Fast there to choose.
  await control.locator('summary').click();
  await shows(control, false);
  await unstated.waitFor();
  await flip(control, true);
  await shows(control, true);
  await say(chat.id, 'fast-turn');
  await until(async () => (await speed(chat.id)).sent_fast && !(await speed(chat.id)).busy);
  // Running: the same answer, and the same words.
  assert.equal((await speed(chat.id)).unstated, true);
  await unstated.waitFor();
  await flip(control, false);
  await shows(control, false);
  await say(chat.id, 'standard-turn');
  await until(async () => (await speed(chat.id)).sent_fast === false && !(await speed(chat.id)).busy);
  const tiers = async () => (await log()).filter(f => f.method === 'turn/start').map(f => f.params.serviceTierForTurn);
  assert.deepEqual(await tiers(), ['priority', 'default']);
  // Before a first message too: Codex's own list tells, and nothing can be chosen.
  const unknown = await api('/workspaces/' + workspace.id + '/sessions', { provider: 'codex', interaction_mode: 'structured', title: 'Unknown', endpoint_profile_id: profile.id, model: 'private-model' });
  const other = await pageFor(paneFor('unknown', unknown));
  const stopped = other.locator('.chat-effort');
  await other.locator('.chat-model').waitFor();
  await until(async () => (await speed(unknown.id)).supported === false);
  await without(stopped);
  assert.equal((await speed(unknown.id)).unknown_model, true);
  await shot(other, 'unknown-model');
  await other.close();
  // Codex would drop the tier of a model it does not know: said, not shown as on.
  const model = async id => {
    await api('/sessions/' + chat.id + '/conversation/model', { model: id });
    await until(async () => (await speed(chat.id)).supported === false);
    await without(control);
    assert.equal(await unstated.count(), 0);
  };
  await model('private-model');
  await model('gpt-plain');
  assert.deepEqual(await page.locator('.chat-failure').allInnerTexts(), []);
  assert.deepEqual(browser.errors, []);
});

/** An endpoint of one's own whose list a test changes: what it lists, how long it takes, whether it answers. While `hold` is set an answer waits in `held` until it is called. */
async function changing(t, api, more = {}) {
  const endpoint = { data: [
    { id: 'gpt-fixture', object: 'model' },
    { id: 'gpt-fixture-none', serviceTiers: [] },
    { id: 'gpt-fixture-flex', service_tiers: [{ id: 'flex', name: 'Flex' }] },
    { id: 'private-model', object: 'model' },
  ], delay: 0, down: false, hold: false, held: [], asked: 0 };
  const server = createServer((_, response) => {
    endpoint.asked++;
    if (!endpoint.hold) return void setTimeout(() => answer(response, endpoint.data), endpoint.delay);
    // What it would have said when it was asked.
    const { data } = endpoint;
    endpoint.held.push(() => answer(response, data));
  });
  const answer = (response, data) => {
    if (endpoint.down) return response.writeHead(500).end('{}');
    response.setHeader('content-type', 'application/json').end(JSON.stringify({ object: 'list', data }));
  };
  await new Promise(done => server.listen(0, '127.0.0.1', done));
  t.after(() => server.close());
  endpoint.profile = await api('/endpoint-profiles', { provider: 'codex', name: 'Own endpoint', endpoint_url: `http://127.0.0.1:${server.address().port}/v1`, secret_ref: 'env:TENDLY_SECRET_OWN', model: 'gpt-fixture', ...more });
  return endpoint;
}
/** Turns sent and waited for without reading the speed control, which must not matter to them. */
function turns({ api, workspace, say, log, speed }) {
  const sent = async () => (await log()).filter(f => f.method === 'turn/start').map(f => f.params.serviceTierForTurn);
  const events = async id => (await api(`/sessions/${id}/conversation`)).events;
  const ended = async id => (await events(id)).filter(e => e.type === 'turn' && e.status !== 'running').length;
  return {
    sent, events,
    async chat(profile, more = {}) {
      const chat = await api('/workspaces/' + workspace.id + '/sessions', { provider: 'codex', interaction_mode: 'structured', title: 'Own', endpoint_profile_id: profile.id, ...more });
      await this.choose(chat.id);
      return chat;
    },
    async choose(id) {
      const { configuration_revision } = await speed(id);
      assert.equal((await api(`/sessions/${id}/conversation/speed`, { fast: true, configuration_revision }, 'PUT')).fast, true);
    },
    /** Sends one message, and answers the tier its turn asked for. */
    async turn(id, text) {
      const before = await ended(id);
      await say(id, text);
      await until(async () => await ended(id) > before, 25000, text);
      return (await sent()).at(-1);
    },
    said: async id => (await events(id)).filter(e => e.type === 'error').map(e => e.message).join('\n'),
  };
}
/** A ticket planned by a Claude Code brain, and that brain's tool calls. */
async function planned(all, ticket) {
  const { api, profile, say, browser } = all;
  const claude = await profile('claude_code', 'Planner');
  await browser.context.route('**/api/endpoint-profiles/' + claude.id + '/models', route => route.fulfill({ json: { models: [] } }));
  const brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: claude.id });
  const replies = async () => (await api(`/sessions/${brain.id}/conversation`)).events.filter(e => e.role === 'assistant' && e.text?.startsWith('tendly-call: ')).map(e => e.text);
  const call = async (name, args) => {
    const before = (await replies()).length;
    await until(async () => (await api(`/sessions/${brain.id}/conversation`)).events.findLast(e => e.type === 'turn')?.status !== 'running');
    await say(brain.id, 'tendly-call ' + JSON.stringify({ name, arguments: args }));
    await until(async () => (await replies()).length > before, 25000, args.action);
    return (await replies()).at(-1);
  };
  await call('tendly_ticket', { action: 'plan', title: 'Own plan', tickets: [{ key: 'A', title: 'Speed A', task: 'Check speed', provider: 'codex', deliverable: 'conclusion', workspace: 'E2E', codex_fast: true, ...ticket }] });
  const requirement = (await api('/orchestrator/requirements?brain_session_id=' + brain.id)).requirements[0];
  const path = '/orchestrator/requirements/' + (requirement.requirement?.id ?? requirement.id);
  return { brain, call, path, ticket: async () => (await api(path)).tickets[0] };
}

test('another model of the same endpoint, listed without Fast, takes a chat back to Standard', async t => {
  const all = await setup(t), { api, speed } = all, run = turns(all);
  const { profile } = await changing(t, api);
  const models = ['gpt-fixture-none', 'gpt-fixture-flex'], tiers = [], chats = [];
  for (const model of models) {
    const chat = await run.chat(profile);
    await api(`/sessions/${chat.id}/configuration`, { endpoint_profile_id: profile.id, model, confirmed: true }, 'PATCH');
    tiers.push(await run.turn(chat.id, 'moved'));
    chats.push(chat.id);
  }
  assert.deepEqual(tiers, ['default', 'default']);
  for (const id of chats) {
    assert.equal((await speed(id)).fast, false);
    assert.match(await run.said(id), /Fast was turned off/);
  }
});

test('a ticket given a model listed without Fast starts, and restarts, as Standard', async t => {
  const all = await setup(t), { api } = all, run = turns(all);
  const { profile } = await changing(t, api);
  const plan = await planned(all, { endpoint_id: profile.id });
  const { id } = await plan.ticket();
  const said = await plan.call('tendly_ticket', { action: 'update', ticket_id: id, changes: { model: 'gpt-fixture-none' } });
  await api(plan.path + '/approve', null);
  const settled = async before => { await until(async () => (await run.sent()).length > before && (await plan.ticket()).activity === 'idle', 30000, 'worker'); return (await run.sent()).at(-1); };
  assert.equal(await settled(0), 'default');
  assert.match(said, /codex_fast_note.*Fast was turned off/);
  const restart = async changes => {
    const before = (await run.sent()).length;
    await plan.call('tendly_ticket', { action: 'restart', ticket_id: id, ...changes });
    return settled(before);
  };
  assert.equal(await restart({ codex_fast: true }), 'priority');
  assert.equal(await restart({ model: 'gpt-fixture-none' }), 'default');
  assert.equal((await plan.ticket()).codex_fast, false);
});

test('a model outside the ones a profile offers is judged by the whole list', async t => {
  const all = await setup(t), { api } = all, run = turns(all);
  const { profile } = await changing(t, api, { models: ['gpt-fixture'] });
  const chat = await run.chat(profile);
  assert.equal(await run.turn(chat.id, 'offered'), 'priority');
  await api(`/sessions/${chat.id}/conversation/model`, { model: 'gpt-fixture-none' });
  assert.equal(await run.turn(chat.id, 'switched'), 'default');
});

test('a list read again counts for a running chat, whose control tells this turn from the next', async t => {
  const all = await setup(t), { api, speed, say, pageFor, browser } = all, run = turns(all);
  const endpoint = await changing(t, api);
  const { profile } = endpoint;
  const chat = await run.chat(profile);
  assert.equal(await run.turn(chat.id, 'first'), 'priority');
  assert.equal((await speed(chat.id)).unstated, true);
  const relist = async more => {
    endpoint.data = [{ id: 'gpt-fixture', ...more }];
    await api(`/endpoint-profiles/${profile.id}/models`, {});
  };
  await relist({ serviceTiers: [] });
  assert.equal(await run.turn(chat.id, 'listed without'), 'default');
  await relist({});
  assert.equal(await run.turn(chat.id, 'silent again'), 'priority');
  const page = await pageFor(paneFor('own', chat));
  const control = page.locator('.chat-effort');
  await control.locator('summary').click();
  await shows(control, true);
  await say(chat.id, 'hold');
  await until(async () => (await speed(chat.id)).sent_fast && (await speed(chat.id)).busy);
  await relist({ service_tiers: [] });
  await page.reload();
  await control.locator('summary').click();
  await control.getByText('本轮已请求 Fast。').waitFor();
  await control.getByText(/未提供 Fast。 下一轮使用 Standard。/).waitFor();
  await without(control);
  assert.equal(await control.locator('summary .chat-fast-mark').count(), 0, 'not shown as on');
  await shot(page, 'refreshed-busy');
  await api(`/sessions/${chat.id}/conversation/interrupt`, {});
  await until(async () => !(await speed(chat.id)).busy);
  assert.equal(await run.turn(chat.id, 'second'), 'default');
  const now = await speed(chat.id);
  assert.deepEqual([now.fast, now.supported, now.sent_fast, now.unsent], [true, false, false, 'endpoint_no_fast']);
  await control.getByText('上轮使用 Standard，Fast 没有发出。').waitFor();
  assert.deepEqual(browser.errors, []);
});

test('a Fast turn has the list read first, and runs as Standard when it cannot be', async t => {
  const all = await setup(t), { api, speed, gateway } = all, run = turns(all);
  const endpoint = await changing(t, api);
  const chat = await run.chat(endpoint.profile);
  // Nothing is remembered across a restart, and the control is not opened.
  endpoint.down = true;
  await gateway.restart();
  assert.equal(await run.turn(chat.id, 'unread'), 'default');
  assert.match(await run.said(chat.id), /model list could not be read, so Fast was not sent/);
  assert.equal((await speed(chat.id)).fast, true);
  endpoint.down = false;
  endpoint.delay = 1500;
  await gateway.restart();
  assert.equal(await run.turn(chat.id, 'slow list'), 'priority');
  endpoint.data = [{ id: 'gpt-fixture', serviceTiers: [] }];
  await gateway.restart();
  assert.equal(await run.turn(chat.id, 'slow and without'), 'default');
});

test('what a client found out of a model stays known once it stops, until something changes', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'tendly-version-'));
  t.after(() => rm(dir, { recursive: true }));
  const version = join(dir, 'version');
  await writeFile(version, '0.179.0');
  // Codex's own list cannot be had, so only a turn can tell.
  const all = await setup(t, { FIXTURE_CODEX_OWN_LIST: 'none', FIXTURE_CODEX_VERSION: version });
  const { api, speed, pageFor, board, browser } = all, run = turns(all);
  const { profile } = await changing(t, api);
  const chat = await run.chat(profile, { model: 'private-model' });
  assert.equal(await run.turn(chat.id, 'first'), 'default');
  await api(`/sessions/${chat.id}/stop`, {});
  const stopped = await speed(chat.id);
  assert.deepEqual([stopped.fast, stopped.supported, stopped.unknown_model, stopped.unsent], [true, false, true, 'unknown_model']);
  const page = await pageFor(paneFor('own', chat));
  const control = page.locator('.chat-effort');
  await control.locator('summary').click();
  await control.getByText(/Codex 不认识这个模型，Fast 不会发出。/).waitFor();
  assert.doesNotMatch(await control.innerText(), /下一轮 · Fast/);
  await shot(page, 'unknown-stopped');
  assert.equal(await run.turn(chat.id, 'again'), 'default');
  await api(`/sessions/${chat.id}/stop`, {});
  // Another version of Codex may know it.
  await writeFile(version, '0.180.0');
  assert.equal((await speed(chat.id)).supported, true);
  await writeFile(version, '0.179.0');
  assert.equal((await speed(chat.id)).supported, false);

  const plan = await planned(all, { endpoint_id: profile.id, model: 'private-model' });
  await api(plan.path + '/approve', null);
  await until(async () => (await plan.ticket()).activity === 'idle', 30000, 'worker');
  const { id, session_id } = await plan.ticket();
  assert.equal((await run.sent()).at(-1), 'default');
  await api(`/sessions/${session_id}/stop`, {});
  const details = await board(plan.brain.id);
  await details.locator(`[data-ticket="${id}"] .openable`).click();
  const editor = details.locator('.ticket-speed');
  await editor.getByText(/Codex 不认识这个模型，Fast 不会发出。/).waitFor();
  assert.doesNotMatch(await editor.innerText(), /下一轮 · Fast/);
  await shot(details, 'unknown-stopped-ticket');
  // Another model is judged by itself.
  await api(`/sessions/${chat.id}/configuration`, { endpoint_profile_id: profile.id, model: 'gpt-fixture', confirmed: true }, 'PATCH');
  assert.equal((await speed(chat.id)).supported, true);
  assert.equal(await run.turn(chat.id, 'known'), 'priority');
  assert.deepEqual(browser.errors, []);
});

test('an old list that is answered last changes neither what the control says nor what is sent', async t => {
  const all = await setup(t), { api, speed, gateway, pageFor, browser } = all, run = turns(all);
  // Read one after the other as the gateway starts, the newest first: once this one is asked for, the other is done with.
  const last = await changing(t, api, { name: 'Last' });
  const endpoint = await changing(t, api);
  const chat = await run.chat(endpoint.profile);
  endpoint.hold = true;
  last.asked = 0;
  await gateway.restart();
  await until(() => endpoint.held.length === 1, 15000, 'the list read at the start');
  endpoint.hold = false;
  const relist = async more => {
    endpoint.data = [{ id: 'gpt-fixture', ...more }];
    await api(`/endpoint-profiles/${endpoint.profile.id}/models`, {});
  };
  await relist({ serviceTiers: [] });
  const page = await pageFor(paneFor('own', chat));
  const control = page.locator('.chat-effort');
  await control.locator('summary').click();
  await control.getByText(/未提供 Fast。 下一轮使用 Standard。/).waitFor();
  endpoint.held.shift()();
  await until(() => last.asked > 0, 15000, 'the old answer to be taken');
  assert.equal((await speed(chat.id)).supported, false);
  assert.equal(await control.getByText(/未提供 Fast。 下一轮使用 Standard。/).count(), 1);
  assert.equal(await run.turn(chat.id, 'after the old answer'), 'default');
  // Read again with the page open, it says what the next turn will be, running or not.
  for (const stop of [false, true]) {
    if (stop) await api(`/sessions/${chat.id}/stop`, {});
    await relist({});
    await shows(control, true);
    await relist({ serviceTiers: [] });
    await control.getByText(/未提供 Fast。 下一轮使用 Standard。/).waitFor();
    await relist({});
    await shows(control, true);
    assert.equal(await run.turn(chat.id, 'silent again'), 'priority');
  }
  assert.deepEqual(browser.errors, []);
});

test('a ticket restarted from its page without a word on speed keeps Fast only where it can, and says so', async t => {
  const all = await setup(t), { api, board, browser } = all, run = turns(all);
  const endpoint = await changing(t, api);
  const plan = await planned(all, { endpoint_id: endpoint.profile.id });
  await api(plan.path + '/approve', null);
  await until(async () => (await plan.ticket()).activity === 'idle', 30000, 'worker');
  const { id } = await plan.ticket();
  const page = await board(plan.brain.id);
  const details = page.locator('dialog.ticket-details[open]');
  // The ticket's own: the page also asks whether its session is to restart.
  const restarted = response => response.request().method() === 'POST' && response.url().endsWith(`/tickets/${encodeURIComponent(id)}/restart`);
  const restart = async () => {
    await page.locator(`[data-ticket="${id}"] .openable`).click();
    await details.locator('.td-status').waitFor();
    if (!await details.locator('#td-configuration').count()) {
      // In the menu, or the one loud button once its worker is held up.
      const move = details.locator('button').filter({ hasText: '换端点续做' });
      if (!await move.isVisible()) await details.locator('[aria-haspopup=menu]').click();
      await move.click();
    }
    const [answer] = await Promise.all([
      page.waitForResponse(restarted),
      details.locator('[form=td-configuration]').click(),
    ]);
    assert.equal(answer.status(), 200, await answer.text());
    const sent = answer.request().postDataJSON();
    assert.equal(sent.endpoint_id, endpoint.profile.id);
    assert.ok(!('codex_fast' in sent), JSON.stringify(sent));
    await details.waitFor({ state: 'detached' });
  };
  const settled = async before => { await until(async () => (await run.sent()).length > before && (await plan.ticket()).activity === 'idle', 30000, 'worker'); return (await run.sent()).at(-1); };
  let before = (await run.sent()).length;
  await restart();
  assert.equal(await settled(before), 'priority');
  assert.equal(await page.locator('.toast').count(), 0);

  await page.locator(`[data-ticket="${id}"] .openable`).click();
  await selected(details.locator('.ticket-speed'), true);
  endpoint.data = [{ id: 'gpt-fixture', serviceTiers: [] }];
  await api(`/endpoint-profiles/${endpoint.profile.id}/models`, {});
  // The open page follows the list too.
  await details.locator('.ticket-speed').getByText(/未提供 Fast。 下一轮使用 Standard。/).waitFor();
  await details.getByRole('button', { name: '关闭', exact: true }).click();
  before = (await run.sent()).length;
  await restart();
  await page.locator('.toast').getByText('这个模型在当前接口上没有 Fast，或 Codex 不认识它，工单已从 Fast 切回 Standard。').waitFor();
  await shot(page, 'restart-dropped');
  assert.equal(await settled(before), 'default');
  assert.equal((await plan.ticket()).codex_fast, false);
  await assert.rejects(api(`/orchestrator/tickets/${id}/restart`, { codex_fast: true }), /do not advertise Codex Fast/);
  assert.deepEqual(browser.errors, []);
});

test('Fast goes off once a list slower than a change of model is there', async t => {
  const all = await setup(t), { api, speed, gateway } = all, run = turns(all);
  const endpoint = await changing(t, api);
  const stopped = await run.chat(endpoint.profile), running = await run.chat(endpoint.profile);
  endpoint.hold = true;
  await gateway.restart();
  await until(() => endpoint.held.length, 15000, 'the list read at the start');
  await api(`/sessions/${running.id}/start`, {});
  await Promise.all([
    api(`/sessions/${stopped.id}/configuration`, { endpoint_profile_id: endpoint.profile.id, model: 'gpt-fixture-none', confirmed: true }, 'PATCH'),
    api(`/sessions/${running.id}/conversation/model`, { model: 'gpt-fixture-none' }),
  ]);
  endpoint.hold = false;
  for (const answer of endpoint.held.splice(0)) answer();
  for (const { id } of [stopped, running]) {
    await until(async () => !(await speed(id)).fast, 10000, 'Fast to go off');
    assert.match(await run.said(id), /Fast was turned off/);
    assert.equal(await run.turn(id, 'moved'), 'default');
  }
});

test('a ticket on a paired machine has no Fast, and is sent out anew without one', async t => {
  const rig = await startRig();
  t.after(() => rig.close());
  const { mine, theirs, there, line } = rig;
  const { profile } = await changing(t, theirs.api, { secret_ref: undefined, environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } } });
  const ticket = { provider: 'codex', endpoint_id: profile.id, model: 'gpt-fixture-none', deliverable: 'conclusion', acceptance: [] };
  await rig.plan('Paired', ticket);
  await rig.settled('Paired', item => item.remote?.status === 'finished', 'the first worker');
  const { id } = await rig.find('Paired');
  const page = await openPanel(t, rig);
  // As an earlier version left it, and with a worker that was interrupted.
  await page.route(/\/api\/orchestrator\/requirements(\/[^/]+)?(\?|$)/, async route => {
    if (route.request().method() !== 'GET') return route.continue();
    const response = await route.fetch(), json = await response.json();
    for (const item of (json.requirements ?? [json]).flatMap(view => view.tickets ?? [])) if (item.id === id && item.remote) {
      Object.assign(item, { activity: 'stopped', codex_fast: true });
      Object.assign(item.remote, { status: 'interrupted', reason: 'restarted', can_continue: true });
    }
    await route.fulfill({ response, json });
  });
  await page.reload();
  const dialog = await openTicket(page, id), actions = dialog.locator('[data-remote-actions]');
  assert.equal(await dialog.locator('.ticket-speed').count(), 0);
  await actions.getByRole('button', { name: '重派…' }).click();
  await until(async () => await actions.locator('[data-anew-endpoint]').inputValue() === profile.id, 12000, 'its own endpoint');
  const starts = () => line.asked.filter(call => call.endsWith('/start')).length, before = starts();
  const [answer] = await Promise.all([
    page.waitForResponse(response => response.request().method() === 'POST' && response.url().endsWith(`/tickets/${encodeURIComponent(id)}/restart`)),
    actions.locator('.there-buttons.end .primary').click(),
  ]);
  assert.equal(answer.status(), 200, await answer.text());
  assert.ok(!('codex_fast' in answer.request().postDataJSON()));
  await until(() => starts() > before, 30000, 'the next run');
  await rig.settled('Paired', item => item.remote?.status === 'finished', 'the next worker');
  const sent = (await readFile(join(there.home, 'clients.log'), 'utf8')).trim().split('\n').map(JSON.parse).filter(frame => frame.method === 'turn/start');
  assert.ok(sent.length >= 2 && sent.every(frame => frame.params.serviceTierForTurn === 'default'));
  assert.match(await rig.ask('Asked for', { ...ticket, model: 'gpt-fixture', codex_fast: true }), /do not support Fast yet/);
  assert.equal(await rig.find('Asked for'), undefined);
});
