// Two paired gateways for the tickets one sends to the other: `here` plans and
// judges, `there` works. Each has its own state, port and clone of one
// repository, and both run synthetic clients. A small proxy stands between
// them, which can be unplugged, lose an answer, or say what an older version
// says; whatever else happens is the two gateways' own doing.
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdir, writeFile } from 'node:fs/promises';
import { createServer, request as httpRequest } from 'node:http';
import { join } from 'node:path';
import { modelCatalog, openBrowser, setLayout, startGateway, until } from './harness.mjs';

export const SHOTS = process.env.TENDLY_E2E_SHOTS;
export const SIZES = {
  desktop: { viewport: { width: 1440, height: 1000 } },
  'phone-390': { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 },
};
/** In a ticket's task: its worker stays in its turn instead of answering at once. */
export const BUSY = 'KEEP WORKING';

/** The line between the machines. Everything passes until told otherwise. */
async function wire() {
  let to;
  const line = {
    /** Nothing gets through. */
    unplugged: false,
    /** Calls (`POST /start`, by the end of their path) that are done there and whose answer never comes back. */
    lose: [],
    /** Changes the answer to `/api/peer/hello`. */
    hello: undefined,
    /** What was asked about runs, in order. */
    asked: [],
  };
  const server = createServer((request, response) => {
    const path = new URL(request.url, 'http://x').pathname;
    if (line.unplugged) return request.socket.destroy();
    // Without a channel the calls are plain HTTP, which is what can be told apart here.
    if (path === '/api/peer/channel') return response.writeHead(404).end();
    const named = `${request.method} ${path}`;
    if (path.startsWith('/api/peer/runs/')) line.asked.push(named);
    const lost = line.lose.some(call => named.startsWith(call.split(' ')[0]) && path.endsWith(call.split(' ')[1]));
    const { 'x-tendly-channel': _, ...headers } = request.headers;
    const onward = httpRequest({ host: '127.0.0.1', port: to, method: request.method, path: request.url, headers }, answer => {
      const parts = [];
      answer.on('data', part => parts.push(part));
      answer.on('error', () => response.destroy());
      answer.on('end', () => {
        if (lost || line.unplugged) return request.socket.destroy();
        let body = Buffer.concat(parts);
        if (/^\/api\/peer\/(pair|hello)$/.test(path) && answer.statusCode === 200) {
          let said = JSON.parse(body);
          delete said.channel;
          if (path.endsWith('hello') && line.hello) said = line.hello(said);
          body = Buffer.from(JSON.stringify(said));
        }
        const { 'transfer-encoding': __, 'content-length': ___, ...rest } = answer.headers;
        response.writeHead(answer.statusCode, { ...rest, 'content-length': body.length }).end(body);
      });
    });
    onward.on('error', () => request.socket.destroy());
    request.pipe(onward);
  });
  await new Promise(done => server.listen(0, '127.0.0.1', done));
  // A test that failed before it could close this one still ends.
  server.unref();
  return Object.assign(line, {
    base: `http://localhost:${server.address().port}`,
    lead: port => { to = port; },
    close: () => new Promise(done => { server.close(done); server.closeAllConnections(); }),
  });
}

/** `old` is another build to run there. */
export async function startRig({ old } = {}) {
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
  const line = await wire();
  const label = (name, address) => base => ({ TENDLY_INSTANCE_LABEL: name, TENDLY_PUBLIC_URL: `${address ?? base}/`, ...(address && { TENDLY_ALLOWED_ORIGINS: address }) });
  const [here, there] = await Promise.all([
    startGateway({ env: label('mac-here') }),
    startGateway({ host: 'localhost', ...(old && { server: old }), env: label('studio', line.base) }),
  ]);
  line.lead(new URL(there.base).port);
  const [mine, theirs] = await Promise.all([openBrowser(here), openBrowser(there)]);
  await mine.api('/workspaces', { name: 'Shop', root_path: here.workspace });
  const clone = join(there.home, 'shop');
  execFileSync('git', ['clone', '-q', here.workspace, clone]);
  await theirs.api('/workspaces', { name: 'shop', root_path: clone });
  const { link } = await theirs.api('/peers/invite', { grant: 'spawn', origin: line.base });
  await mine.api('/peers', { invite: link, grant: 'spawn' });
  const machine = (await mine.api('/peers')).peers[0].id;

  // The super agent's own does not stay in its turn: it passes on tasks that say so.
  const endpoint_url = await modelCatalog();
  const profile = (api, name, more) => api('/endpoint-profiles', { name, provider: 'claude_code', endpoint_url, environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' }, ...more } });
  const works = { FIXTURE_WORKS_ON: { kind: 'literal', value: BUSY } };
  const [local, remote, own] = await Promise.all([profile(mine.api, 'Claude here', works), profile(theirs.api, 'Claude there', works), profile(mine.api, 'Claude brain')]);
  const brain = await mine.api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: own.id });
  await setLayout(mine.api, { type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });

  const say = (api, session, content) => api(`/sessions/${session}/conversation/message`, { id: randomUUID(), content, target_ref: { kind: 'session', id: session } });
  /** A session's agent calls one of Tendly's tools. */
  const tool = (api, session, name, args) => say(api, session, `tendly-call ${JSON.stringify({ name, arguments: args })}`);
  const events = async (api, session) => (await api(`/sessions/${session}/conversation`)).events;
  const requirements = async () => (await mine.api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements ?? [];
  const find = async title => (await requirements()).flatMap(view => view.tickets).find(ticket => ticket.title === title);
  const settled = (title, holds, what, ms = 45000) => until(async () => { const item = await find(title); return item && holds(item); }, ms, `${title}: ${what}`);

  return {
    here, there, mine, theirs, line, machine, brain, local, remote, say, tool, events, find, settled, requirements,
    /** Asks for a ticket as the super agent does; the answer to it, as its client got it. */
    async ask(title, more = {}) {
      const before = (await events(mine.api, brain.id)).length;
      await tool(mine.api, brain.id, 'tendly_ticket', { action: 'plan', title, tickets: [{
        key: 'T', title, task: 'Look into it', provider: 'claude_code', deliverable: 'code', review: false, workspace: 'Shop',
        endpoint_id: remote.id, machine: 'studio', acceptance: [{ label: 'total.txt is there', kind: 'command', run: 'test -f total.txt' }], ...more,
      }] });
      let answer;
      await until(async () => (answer = (await events(mine.api, brain.id)).slice(before).find(event => event.role === 'assistant' && event.text?.startsWith('tendly-call:'))), 20000, 'the answer to the plan');
      return answer.text;
    },
    /** A ticket planned and approved. */
    async plan(title, more) {
      const answer = await this.ask(title, more);
      const view = (await requirements()).find(view => view.tickets.some(ticket => ticket.title === title));
      if (!view) throw Error(`not planned: ${answer}`);
      await mine.api(`/orchestrator/requirements/${view.requirement.id}/approve`, null);
      return find(title);
    },
    /** The session there that works on a ticket, once its client runs. */
    async worker(title, status = 'running') {
      await settled(title, item => item.remote?.session_id && item.remote.status === status, `to be ${status} there`);
      return theirs.api(`/sessions/${(await find(title)).remote.session_id}`);
    },
    /** Its worker commits a file and hands over, there or here. */
    async deliver(api, session, file = 'total.txt', summary = 'The total is right') {
      await commit(session.checkout_path, file);
      await tool(api, session.id, 'tendly_report', { state: 'ready', summary });
    },
    async close() {
      await mine.close(); await theirs.close();
      await here.stop(); await there.stop();
      await line.close();
    },
  };
}

export async function commit(checkout, file) {
  await writeFile(join(checkout, file), '42\n');
  execFileSync('git', ['add', file], { cwd: checkout });
  execFileSync('git', ['-c', 'user.name=e2e', '-c', 'user.email=e2e@example.invalid', 'commit', '-qm', `Add ${file}`], { cwd: checkout });
}

/** The super agent's page here, of its own size and colours, with its ticket panel open. */
export async function openPanel(t, rig, options = {}) {
  const context = await rig.mine.browser.newContext({ locale: 'zh-CN', ...SIZES.desktop, ...options });
  t.after(() => context.close());
  await context.request.post(rig.here.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: rig.here.token } });
  const page = await context.newPage();
  page.setDefaultTimeout(12000);
  await page.goto(rig.here.base + '/');
  if (page.viewportSize().width < 600) await page.locator('.orch-sheet-handle').click();
  return page;
}
export async function openTicket(page, id) {
  const row = page.locator(`.orch-drawer [data-ticket="${id}"]`);
  await row.locator('.tr').click({ position: { x: 60, y: 10 } });
  const dialog = page.locator('dialog.ticket-details[open]');
  await dialog.waitFor();
  return dialog;
}
export async function shoot(page, name) {
  if (!SHOTS) return;
  await page.waitForTimeout(500);
  await page.screenshot({ path: join(SHOTS, `${name}.png`) });
}
