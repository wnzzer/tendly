// Two paired gateways for the tickets one sends to the other: `here` plans and
// judges, `there` works. Each has its own state, port and clone of one
// repository, and both run synthetic clients. A small proxy stands between
// them, which can be unplugged, lose an answer, or say what an older version
// says; whatever else happens is the two gateways' own doing.
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { createServer, request as httpRequest } from 'node:http';
import { connect, createServer as createTcpServer } from 'node:net';
import { join } from 'node:path';
import { modelCatalog, openBrowser, setLayout, startGateway, until } from './harness.mjs';

export const SHOTS = process.env.TENDLY_E2E_SHOTS;
export const SIZES = {
  desktop: { viewport: { width: 1440, height: 1000 } },
  'phone-390': { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 },
};
/** In a ticket's task: its worker stays in its turn instead of answering at once. */
export const BUSY = 'KEEP WORKING';

/**
 * The line to a machine. Everything passes until told otherwise. The way
 * `back` is a line as well, unplugged with the other: a machine that got to
 * the first by itself would keep a connection there, and be called over that.
 */
async function wire(other) {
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
    if (line.unplugged || other?.unplugged) return request.socket.destroy();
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
        if (lost || line.unplugged || other?.unplugged) return request.socket.destroy();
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

/**
 * The line for a machine that only calls: what passes is sealed, so this one
 * knows connections and no calls. It can be cut, or go silent with every
 * connection still open, as one does whose far end lost its network.
 */
export async function cable() {
  let to, silent = false, cut = false;
  const pairs = new Set();
  const server = createTcpServer(near => {
    if (cut) return near.resetAndDestroy();
    const far = connect(to, '127.0.0.1'), pair = [near, far];
    pairs.add(pair);
    const end = () => { near.destroy(); far.destroy(); pairs.delete(pair); };
    for (const [from, onto] of [[near, far], [far, near]]) {
      from.on('data', part => { if (!silent && !onto.write(part)) { from.pause(); onto.once('drain', () => from.resume()); } });
      from.on('close', end); from.on('error', end);
    }
  });
  await new Promise(done => server.listen(0, '127.0.0.1', done));
  server.unref();
  const drop = () => { for (const pair of pairs) for (const socket of pair) socket.resetAndDestroy(); };
  return {
    base: `http://localhost:${server.address().port}`,
    lead: port => { to = port; },
    /** Every connection ends, and none is taken. */
    cut() { cut = true; drop(); },
    silence() { silent = true; },
    /** As before; what was silent has lost its place and ends. */
    mend() { if (silent) drop(); silent = cut = false; },
    close: () => new Promise(done => { server.close(done); drop(); }),
  };
}

/** Its page and clients aside, nothing leads to a machine started with this. */
export const ALONE = { TENDLY_PUBLIC_URL: '', TENDLY_TAILSCALE: '', TENDLY_TAILSCALE_BIN: '/nonexistent/tailscale' };

/**
 * `old` is another build to run there. With `borrowed`, the machine there
 * listens on itself only and has no address to give: it is the one that pairs,
 * over a `cable`, and what is asked of it goes over the connection it keeps.
 */
export async function startRig({ old, borrowed = false } = {}) {
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
  const line = await (borrowed ? cable() : wire()), back = borrowed ? undefined : await wire(line), name = borrowed ? 'mac' : 'studio';
  const label = (name, address) => base => ({ TENDLY_INSTANCE_LABEL: name, TENDLY_PUBLIC_URL: `${address ?? base}/`, ...(address && { TENDLY_ALLOWED_ORIGINS: address }) });
  const [here, there] = await Promise.all([
    startGateway({ env: borrowed ? base => ({ ...ALONE, ...label('box', line.base)(base) }) : label('mac-here', back.base) }),
    startGateway({ host: 'localhost', ...(old && { server: old }), env: borrowed ? () => ({ ...ALONE, TENDLY_INSTANCE_LABEL: name }) : label(name, line.base) }),
  ]);
  line.lead(new URL(borrowed ? here.base : there.base).port);
  back?.lead(new URL(here.base).port);
  const [mine, theirs] = await Promise.all([openBrowser(here), openBrowser(there)]);
  await mine.api('/workspaces', { name: 'Shop', root_path: here.workspace });
  const clone = join(there.home, 'shop');
  execFileSync('git', ['clone', '-q', here.workspace, clone]);
  await theirs.api('/workspaces', { name: 'shop', root_path: clone });
  if (borrowed) {
    const { link } = await mine.api('/peers/invite', { grant: 'spawn', origin: line.base });
    await theirs.api('/peers', { invite: link, grant: 'control' });
  } else {
    const { link } = await theirs.api('/peers/invite', { grant: 'spawn', origin: line.base });
    await mine.api('/peers', { invite: link, grant: 'spawn' });
  }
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
        endpoint_id: remote.id, machine: name, acceptance: [{ label: 'total.txt is there', kind: 'command', run: 'test -f total.txt' }], ...more,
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
      await line.close(); await back?.close();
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

/** What `gateway` asks of the machine it knows as `id`, as its page does: `call` says how it went, `json` takes only a yes. */
export function over(gateway, id) {
  const base = `${gateway.base}/api/machines/${id}`, headers = { 'X-Tendly-Client': 'web', Authorization: `Bearer ${gateway.token}` };
  async function call(method, path, data) {
    const raw = Buffer.isBuffer(data);
    const answer = await fetch(base + path, { method, headers: { ...headers, ...(data !== undefined && { 'content-type': raw ? 'application/octet-stream' : 'application/json' }) }, body: raw || data === undefined ? data : JSON.stringify(data) });
    const text = await answer.text();
    let body = text;
    try { body = JSON.parse(text); } catch {}
    return { status: answer.status, body };
  }
  return {
    base, headers, call,
    async json(...asked) {
      const { status, body } = await call(...asked);
      if (status >= 300) throw Error(`${asked[0]} ${asked[1]}: ${status} ${JSON.stringify(body)}`);
      return body;
    },
  };
}

/** A terminal of the machine `gateway` knows as `id`, by the socket a pane opens. */
export function terminal(gateway, id, session) {
  const { base, headers } = over(gateway, id), reader = new TextDecoder();
  const it = { text: '', closed: false, socket: new WebSocket(`${base.replace('http', 'ws')}/sessions/${session}/pty/ws?cols=100&rows=30`, { headers }) };
  it.socket.binaryType = 'arraybuffer';
  it.socket.onmessage = ({ data }) => { it.text += typeof data === 'string' ? data : reader.decode(data, { stream: true }); };
  it.socket.onclose = () => { it.closed = true; };
  it.open = new Promise((done, fail) => { it.socket.onopen = done; it.socket.onerror = () => fail(Error('no terminal')); });
  it.open.catch(() => {});
  it.type = data => it.socket.send(JSON.stringify({ type: 'input', data }));
  /** Typed before its prompt, words come out twice. */
  it.ready = () => until(() => /[%$#] /.test(it.text), 15000, 'a prompt');
  return it;
}

/** The machine `id` is used over the connection it keeps. */
export const linked = (api, id) => until(async () => {
  const peer = (await api('/peers')).peers.find(peer => peer.id === id);
  return peer?.online && peer.via === 'borrowed';
}, 60000, 'the connection it keeps');

/** While it is down: its pairings are as a version wrote them that knew of one way only. */
export async function forgetBothWays(gateway) {
  const file = join(gateway.home, 'state/peers.json'), kept = await readFile(file, 'utf8');
  if (!/"both_ways":\s*true/.test(kept)) throw Error('it does not say so');
  await writeFile(file, kept.replace(/,\s*"both_ways":\s*true|"both_ways":\s*true,\s*/g, ''));
}
