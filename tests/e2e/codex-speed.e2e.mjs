// All processes, ports, client logs and accounts belong to this test.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { join } from 'node:path';
import { test } from 'node:test';
import { openBrowser, paneFor, setLayout, startGateway, until } from './harness.mjs';

async function setup(t) {
  const gateway = await startGateway({ env: () => ({ TENDLY_SECRET_OWN: 'fixture-only' }) });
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
  return { api, workspace, codex, profile, say, speed, log, pageFor, board, browser };
}
const choice = (control, fast) => control.getByRole('button', { name: fast ? 'Fast' : 'Standard', exact: true });
const selected = (control, fast) => until(async () => (await choice(control, fast).getAttribute('aria-pressed')) === 'true');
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
  const control = page.locator('.orch-chat .chat-speed');
  await control.locator('summary').click();
  await selected(control, false);
  await choice(control, true).click();
  await selected(control, true);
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
  await selected(control, true);
  await page.locator('.chat-speed .chip-menu-panel').evaluate(el => Promise.all(el.getAnimations().map(a=>a.finished)));
  await shot(page, 'brain-phone');
  const bounds = await control.locator('.speed-options').boundingBox();
  assert.ok(bounds.x >= 0 && bounds.x + bounds.width <= 390);
  await say(id, 'slowfail');
  await until(async () => (await speed(id)).failed);
  await control.getByText(/Fast 请求失败/).last().waitFor();
  await page.locator('.orch-chat .chat-failure').getByText('Codex Fast 请求失败，请检查权限或切回 Standard 后重试。').waitFor();
  await choice(control, false).click();
  await selected(control, false);
  await say(id, 'standard-turn');
  await until(async () => !(await speed(id)).busy);
  const frames = (await log()).filter(f => f.method === 'turn/start');
  assert.deepEqual(frames.map(f => f.params.serviceTierForTurn), ['default','priority','priority','priority','default']);
  await api(path + '/conversation/model', { model: 'gpt-plain' });
  await until(async () => (await speed(id)).supported === false);
  await control.getByText(/未提供 Fast/).waitFor();
  assert.ok(await choice(control, true).isDisabled());
  await api(path + '/conversation/model', { model: 'gpt-fixture' });
  await until(async () => (await speed(id)).supported);
  await choice(control, true).click();
  await selected(control,true);
  const spare = await profile('codex','Spare');
  await api(path + '/configuration', { endpoint_profile_id: spare.id, confirmed: true }, 'PATCH');
  assert.equal((await speed(id)).fast, false);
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
  const control = worker.locator('.chat-speed');
  await control.locator('summary').click();
  await selected(control,true);
  await say(a.session_id, 'hold');
  await until(async () => (await speed(a.session_id)).busy);
  await choice(editor,false).click();
  await editor.getByText(/切换将在下一轮生效/).waitFor();
  await api('/sessions/' + a.session_id + '/conversation/interrupt',{});
  await until(async () => !(await speed(a.session_id)).busy);

  await selected(control,false);
  await choice(control,true).click();
  await selected(editor,true);
  assert.equal((await tickets())[0].codex_fast,true);
  const chat = await api('/workspaces/' + workspace.id + '/sessions',{ provider:'codex', interaction_mode:'structured', title:'Isolated', endpoint_profile_id:codex.id });
  await say(chat.id,'another session');
  await until(async () => (await speed(chat.id)).sent_fast === false);
  const ordinary = await pageFor(paneFor('ordinary',chat));
  const separate = ordinary.locator('.chat-speed');
  await separate.locator('summary').click();
  await selected(separate,false);
  await choice(separate,true).click();
  await selected(separate,true);
  await choice(control,false).click();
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
  await editor.getByText('Codex 不认识这个模型，Fast 不会发出，使用 Standard。').waitFor();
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
  const control = page.locator('.chat-speed');
  const unstated = control.getByText('这个接口没有说明是否支持 Fast，由接口决定是否生效。');
  // Not running yet: Standard, with Fast there to choose.
  await control.locator('summary').click();
  await selected(control, false);
  await unstated.waitFor();
  await choice(control, true).click();
  await selected(control, true);
  await say(chat.id, 'fast-turn');
  await until(async () => (await speed(chat.id)).sent_fast && !(await speed(chat.id)).busy);
  // Running: the same answer, and the same words.
  assert.equal((await speed(chat.id)).unstated, true);
  await unstated.waitFor();
  await choice(control, false).click();
  await selected(control, false);
  await say(chat.id, 'standard-turn');
  await until(async () => (await speed(chat.id)).sent_fast === false && !(await speed(chat.id)).busy);
  const tiers = async () => (await log()).filter(f => f.method === 'turn/start').map(f => f.params.serviceTierForTurn);
  assert.deepEqual(await tiers(), ['priority', 'default']);
  // Before a first message too: Codex's own list tells, and nothing can be chosen.
  const unknown = await api('/workspaces/' + workspace.id + '/sessions', { provider: 'codex', interaction_mode: 'structured', title: 'Unknown', endpoint_profile_id: profile.id, model: 'private-model' });
  const other = await pageFor(paneFor('unknown', unknown));
  const stopped = other.locator('.chat-speed');
  await stopped.locator('summary').click();
  await stopped.getByText('Codex 不认识这个模型，Fast 不会发出，使用 Standard。').waitFor();
  assert.ok(await choice(stopped, true).isDisabled());
  await selected(stopped, false);
  assert.equal((await speed(unknown.id)).unknown_model, true);
  await shot(other, 'unknown-model');
  await other.close();
  // Codex would drop the tier of a model it does not know: said, not shown as on.
  const model = async (id, text) => {
    await api('/sessions/' + chat.id + '/conversation/model', { model: id });
    await until(async () => (await speed(chat.id)).supported === false);
    await control.getByText(text).waitFor();
    assert.ok(await choice(control, true).isDisabled());
    assert.equal(await unstated.count(), 0);
  };
  await model('private-model', /Codex 不认识这个模型/);
  await model('gpt-plain', /未提供 Fast/);
  assert.deepEqual(await page.locator('.chat-failure').allInnerTexts(), []);
  assert.deepEqual(browser.errors, []);
});
