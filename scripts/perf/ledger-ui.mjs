// Measures the super agent screens on a large ledger (PERF-UI), against a
// throwaway gateway: its own state directory and port, synthetic clients,
// dispatch paused. It never touches ~/.tendly or a running gateway, and stops
// what it started by PID.
//
//   node scripts/perf/ledger-ui.mjs prepare <home> <requirements> <tickets> <seed binary> <server>
//   node scripts/perf/ledger-ui.mjs measure <home> <server> <web dir> [label]
//
// `prepare` boots the server once (so the database exists), stops it, fills
// it with crates/persistence/examples/seed_ledger and pauses dispatch.
// `measure` prints one JSON line: first paint, API sizes and times, WebSocket
// traffic, main-thread time while idle, heap, scrolling and opening the
// finished list and a requirement's page.
import { execFileSync, spawn } from 'node:child_process';
import { chmod, copyFile, mkdir, writeFile } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { createServer } from 'node:net';
import { join, resolve } from 'node:path';
import { chromium } from 'playwright-core';

const ROOT = resolve(import.meta.dirname, '../..');
const FIXTURES = join(ROOT, 'tests/fixtures');
const TOKEN = 'perf-local-token';
const sleep = ms => new Promise(done => setTimeout(done, ms));

function freePort() {
  return new Promise((done, fail) => {
    const server = createServer().listen(0, '127.0.0.1', () => { const { port } = server.address(); server.close(() => done(port)); });
    server.on('error', fail);
  });
}

async function start(home, server, web) {
  const bin = join(home, 'bin');
  await mkdir(bin, { recursive: true }); await mkdir(join(home, 'home'), { recursive: true });
  await writeFile(join(home, 'home', '.zshrc'), '');
  const fixture = async name => { const path = join(bin, name); await copyFile(join(FIXTURES, name), path); await chmod(path, 0o755); return path; };
  const port = await freePort(), base = `http://127.0.0.1:${port}`;
  const output = [];
  const child = spawn(server, ['serve'], {
    cwd: home, stdio: ['ignore', 'pipe', 'pipe'],
    env: {
      // Not what is meant for another Tendly: its TENDLY_STATE_DIR would go before TENDLY_HOME.
      ...Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith('TENDLY_'))),
      HOME: join(home, 'home'), TENDLY_HOME: join(home, 'state'), TENDLY_ADDR: `127.0.0.1:${port}`, TENDLY_TOKEN: TOKEN,
      ...(web ? { TENDLY_WEB_DIR: web } : {}),
      TENDLY_CLAUDE_BIN: await fixture('claude-cli.mjs'), TENDLY_PI_BIN: await fixture('pi-cli.mjs'), TENDLY_CODEX_BIN: await fixture('chat-cli.mjs'),
      TENDLY_CHAT_TEST_LOG: join(home, 'clients.log'), TENDLY_NO_FANS: '1',
    },
  });
  child.stdout.on('data', chunk => output.push(String(chunk)));
  child.stderr.on('data', chunk => output.push(String(chunk)));
  const exited = new Promise(done => child.once('exit', done));
  process.once('exit', () => { if (child.exitCode === null) child.kill('SIGKILL'); });
  for (let i = 0; ; i++) {
    try { if ((await fetch(base + '/api/auth')).status < 500) break; } catch {}
    if (child.exitCode !== null || i > 600) throw Error(`gateway did not start:\n${output.join('').slice(-4000)}`);
    await sleep(100);
  }
  return {
    base, pid: child.pid, output,
    async stop() {
      if (child.exitCode === null) { child.kill('SIGTERM'); await Promise.race([exited, sleep(5000)]); }
      if (child.exitCode === null) child.kill('SIGKILL');
    },
  };
}

async function prepare(home, requirements, tickets, seed, server) {
  if (existsSync(join(home, 'state'))) throw Error(`${home} is prepared already`);
  const workspace = join(home, 'workspace');
  await mkdir(workspace, { recursive: true });
  const git = (...args) => execFileSync('git', args, { cwd: workspace, stdio: 'ignore' });
  git('init', '-q', '-b', 'main'); await writeFile(join(workspace, 'README.md'), '# Fixture\n');
  git('add', '.'); git('-c', 'user.name=perf', '-c', 'user.email=perf@example.invalid', 'commit', '-qm', 'Initial');
  const gateway = await start(home, server);
  await gateway.stop();
  // Paused: the scheduler starts no worker for the seeded queue.
  await writeFile(join(home, 'state', 'orchestrator.json'), JSON.stringify({ paused: true }));
  const out = execFileSync(seed, [join(home, 'state', 'tendly.db'), workspace, String(requirements), String(tickets)], { encoding: 'utf8' });
  await writeFile(join(home, 'seed.json'), out);
  console.log(out.trim());
}

function rssKb(pid) {
  try { return Number(execFileSync('ps', ['-o', 'rss=', '-p', String(pid)], { encoding: 'utf8' }).trim()); } catch { return null; }
}

async function measure(home, server, web, label = '') {
  const { brain } = JSON.parse(await (await import('node:fs/promises')).readFile(join(home, 'seed.json'), 'utf8'));
  const gateway = await start(home, server, web);
  const result = { label };
  try {
    const browser = await chromium.launch({ headless: true, executablePath: process.env.TENDLY_E2E_CHROME ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' });
    const context = await browser.newContext({ viewport: { width: 1600, height: 1000 }, locale: 'zh-CN' });
    const headers = { 'X-Tendly-Client': 'web' };
    const login = await context.request.post(gateway.base + '/api/auth', { headers, data: { token: TOKEN } });
    if (!login.ok()) throw Error(`sign-in failed: ${login.status()}`);
    const api = async (path, data, method = data === undefined ? 'GET' : 'POST') => {
      const response = await context.request.fetch(gateway.base + '/api' + path, { method, headers, data });
      const text = await response.text();
      if (!response.ok()) throw Error(`${method} ${path}: ${response.status()} ${text.slice(0, 300)}`);
      return text ? JSON.parse(text) : undefined;
    };
    // Straight API timings, warm, without the page.
    const timed = async path => {
      const times = []; let bytes = 0;
      for (let i = 0; i < 3; i++) {
        const t0 = performance.now();
        const response = await context.request.fetch(gateway.base + '/api' + path, { headers });
        bytes = (await response.body()).length; times.push(performance.now() - t0);
      }
      return { ms: Math.round(Math.min(...times)), bytes };
    };
    result.api = {
      requirements: await timed(`/orchestrator/requirements?brain_session_id=${brain}`),
      // The panel's list since PERF-UI; an older server answers it in full or refuses it.
      requirements_brief: await timed(`/orchestrator/requirements?brain_session_id=${brain}&brief=true`),
      brains: await timed('/orchestrator/brains'),
      sessions: await timed('/sessions'),
      conversation: await timed(`/sessions/${brain}/conversation`),
    };
    const prior = await api('/canvas/layout');
    await api('/canvas/layout', { expected_revision: prior.revision, layout: { version: 1, root: { type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain } } } }, 'PUT');

    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    const cdp = await context.newCDPSession(page);
    await cdp.send('Network.enable'); await cdp.send('Performance.enable');
    const requests = new Map(), done = [];
    cdp.on('Network.requestWillBeSent', event => requests.set(event.requestId, { url: event.request.url, start: event.timestamp }));
    cdp.on('Network.loadingFinished', event => {
      const request = requests.get(event.requestId);
      if (request) done.push({ path: new URL(request.url).pathname, bytes: event.encodedDataLength, ms: (event.timestamp - request.start) * 1000, at: event.timestamp });
    });
    const ws = { frames: 0, bytes: 0 };
    cdp.on('Network.webSocketFrameReceived', event => { ws.frames++; ws.bytes += event.response.payloadData.length; });

    const t0 = Date.now();
    await page.goto(gateway.base);
    // The ledger is in: the first requirement group (an empty drawer is shown before it loads).
    await page.locator('.orch-drawer section.grp').first().waitFor({ timeout: 120000 });
    result.first_drawer_ms = Date.now() - t0;
    // The brain's conversation is drawn: the main column carries its text.
    await page.waitForFunction(() => (document.querySelector('.orch-main')?.textContent?.length ?? 0) > 3000, null, { timeout: 120000 });
    result.first_screen_ms = Date.now() - t0;
    const metric = async () => Object.fromEntries((await cdp.send('Performance.getMetrics')).metrics.map(m => [m.name, m.value]));
    await sleep(3000);
    // Idle: what the open pane costs while nothing happens.
    ws.frames = 0; ws.bytes = 0; done.length = 0;
    const idleFrom = await metric();
    const IDLE = 30_000;
    // PERF_PROFILE=1: where the idle main thread goes, by function (self time).
    if (process.env.PERF_PROFILE) { await cdp.send('Profiler.enable'); await cdp.send('Profiler.start'); }
    await sleep(IDLE);
    if (process.env.PERF_PROFILE) {
      const { profile } = await cdp.send('Profiler.stop');
      const self = new Map(), byId = new Map(profile.nodes.map(node => [node.id, node]));
      const step = new Map();
      profile.samples.forEach((id, index) => step.set(id, (step.get(id) ?? 0) + (profile.timeDeltas[index] ?? 0)));
      for (const [id, micros] of step) {
        const { callFrame } = byId.get(id);
        const key = `${callFrame.functionName || '(anon)'} ${callFrame.url.split('/').pop()}:${callFrame.lineNumber}`;
        self.set(key, (self.get(key) ?? 0) + micros / 1000);
      }
      result.profile = [...self].filter(([key]) => !key.startsWith('(idle)') && !key.startsWith('(program)')).sort((a, b) => b[1] - a[1]).slice(0, 25).map(([key, ms]) => `${Math.round(ms)}ms ${key}`);
    }
    const idleTo = await metric();
    const polls = done.filter(item => item.path.startsWith('/api/'));
    const byPath = {};
    for (const item of polls) {
      const key = item.path.replace(/[0-9a-f]{8}-[0-9a-f-]{27}/g, ':id');
      const entry = (byPath[key] ??= { count: 0, bytes: 0, ms: 0 });
      entry.count++; entry.bytes += item.bytes; entry.ms += item.ms;
    }
    result.idle_30s = {
      api: Object.fromEntries(Object.entries(byPath).map(([key, v]) => [key, { count: v.count, kb: Math.round(v.bytes / 1024), avg_ms: Math.round(v.ms / v.count) }])),
      api_kb: Math.round(polls.reduce((sum, item) => sum + item.bytes, 0) / 1024),
      ws_frames: ws.frames, ws_kb: Math.round(ws.bytes / 1024),
      script_ms: Math.round((idleTo.ScriptDuration - idleFrom.ScriptDuration) * 1000),
      task_ms: Math.round((idleTo.TaskDuration - idleFrom.TaskDuration) * 1000),
      layout_ms: Math.round((idleTo.LayoutDuration - idleFrom.LayoutDuration) * 1000),
    };
    result.heap_mb = Math.round(idleTo.JSHeapUsedSize / 1048576 * 10) / 10;
    result.dom_nodes = idleTo.Nodes;
    // Scroll the drawer top to bottom, frame by frame.
    result.scroll = await page.evaluate(async () => {
      const box = document.querySelector('.drawer-scroll');
      if (!box) return null;
      const frames = []; let last = performance.now();
      const steps = 60;
      for (let i = 1; i <= steps; i++) {
        box.scrollTop = (box.scrollHeight - box.clientHeight) * i / steps;
        await new Promise(r => requestAnimationFrame(r));
        const now = performance.now(); frames.push(now - last); last = now;
      }
      frames.sort((a, b) => a - b);
      return { height: box.scrollHeight, avg_frame_ms: Math.round(frames.reduce((a, b) => a + b) / frames.length * 10) / 10, worst_frame_ms: Math.round(frames.at(-1)) };
    });
    // Open the finished list, then a finished requirement's page.
    const finished = page.locator('.orch-drawer details.grp.closed > summary');
    if (await finished.count()) {
      const t1 = Date.now();
      await finished.click();
      await page.locator('.orch-drawer details.grp.closed .tr-line').first().waitFor();
      await page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))));
      result.open_finished_ms = Date.now() - t1;
      const t2 = Date.now();
      await page.locator('.orch-drawer details.grp.closed .tr-line button').first().click();
      await page.locator('dialog.requirement-details').first().waitFor({ timeout: 30000 });
      await page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))));
      result.open_requirement_ms = Date.now() - t2;
    }
    result.server_rss_mb = Math.round(rssKb(gateway.pid) / 1024);
    result.errors = errors.slice(0, 5);
    await browser.close();
  } finally {
    await gateway.stop();
  }
  console.log(JSON.stringify(result));
}

const [command, ...args] = process.argv.slice(2);
if (command === 'prepare') await prepare(args[0], Number(args[1]), Number(args[2]), args[3], args[4]);
else if (command === 'measure') await measure(args[0], args[1], args[2], args[3]);
else { console.error('usage: ledger-ui.mjs prepare|measure ...'); process.exit(2); }
