// A throwaway gateway for the browser suite: its own state directory, its own
// port and synthetic clients (tests/fixtures) in place of
// Claude Code, Codex and Pi, so no account, model or network is touched.
// It is stopped by its PID only: a real gateway may be running beside it.
import { execFileSync, spawn } from 'node:child_process';
import { chmod, copyFile, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createServer as createHttpServer } from 'node:http';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { chromium } from 'playwright-core';

const ROOT = resolve(import.meta.dirname, '../..');
const FIXTURES = join(ROOT, 'tests/fixtures');
const TOKEN = 'e2e-local-token';
const BUILT = process.env.TENDLY_E2E_SERVER ?? join(ROOT, 'target/debug/tendly-server');

function freePort() {
  return new Promise((done, fail) => {
    const server = createServer().listen(0, '127.0.0.1', () => { const { port } = server.address(); server.close(() => done(port)); });
    server.on('error', fail);
  });
}

async function fixture(dir, name) {
  const path = join(dir, name);
  await copyFile(join(FIXTURES, name), path); await chmod(path, 0o755);
  return path;
}

/**
 * This process's environment without what is meant for another Tendly. Run by
 * one, as an acceptance command is, it has that one's TENDLY_STATE_DIR, which
 * goes before TENDLY_HOME: the gateway here would open the person's own state.
 */
export const outside = () => Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith('TENDLY_') || key.startsWith('TENDLY_E2E_')));

/**
 * Starts a gateway; `stop()` ends it and removes what it wrote. `host` is the
 * name it is opened at (two gateways on one machine need two, or their cookies
 * would be one), `server` another build of it, and `env(base)` adds to its environment.
 */
export async function startGateway({ host = '127.0.0.1', server = BUILT, env = () => ({}) } = {}) {
  const home = await mkdtemp(join(tmpdir(), 'tendly-e2e-'));
  const bin = join(home, 'bin'), workspace = join(home, 'workspace');
  await mkdir(bin); await mkdir(workspace); await mkdir(join(home, 'home'));
  // An empty home makes zsh open its first-run setup instead of a prompt.
  await writeFile(join(home, 'home', '.zshrc'), '');
  // Commits made through the page need a name, now that the gateway's home is its own.
  await writeFile(join(home, 'home', '.gitconfig'), '[user]\n\tname = e2e\n\temail = e2e@example.invalid\n[init]\n\tdefaultBranch = main\n');
  // A repository, as most workspaces are: the Git pane and branch chips have something to show.
  const git = (...args) => execFileSync('git', args, { cwd: workspace, stdio: 'ignore' });
  git('init', '-q', '-b', 'main'); await writeFile(join(workspace, 'README.md'), '# Fixture\n');
  git('add', '.'); git('-c', 'user.name=e2e', '-c', 'user.email=e2e@example.invalid', 'commit', '-qm', 'Initial');
  const port = await freePort(), base = `http://${host}:${port}`;
  const output = [];
  let extra = {};
  const launch = async () => spawn(server, ['serve'], {
    cwd: home,
    stdio: ['ignore', 'pipe', 'pipe'],
    env: {
      ...outside(),
      // Its own home too: the clients' logs and settings it reads are not this machine's.
      HOME: join(home, 'home'),
      TENDLY_HOME: join(home, 'state'),
      TENDLY_ADDR: `127.0.0.1:${port}`,
      TENDLY_TOKEN: TOKEN,
      // A given server is tested as shipped, with the page built into it.
      ...(process.env.TENDLY_E2E_SERVER ? {} : { TENDLY_WEB_DIR: join(ROOT, 'apps/web/dist') }),
      ...(process.env.TENDLY_E2E_WEB_DIR ? { TENDLY_WEB_DIR: process.env.TENDLY_E2E_WEB_DIR } : {}),
      TENDLY_CLAUDE_BIN: await fixture(bin, 'claude-cli.mjs'),
      TENDLY_PI_BIN: await fixture(bin, 'pi-cli.mjs'),
      TENDLY_CODEX_BIN: await fixture(bin, 'chat-cli.mjs'),
      TENDLY_CHAT_TEST_LOG: join(home, 'clients.log'),
      TENDLY_CHAT_TEST_INHERITED: 'kept',
      TENDLY_NO_FANS: '1',
      ...env(base),
      ...extra,
    },
  });
  let child, exited;
  // A test process that dies without stopping it must not leave the gateway behind.
  const orphan = () => { if (child.exitCode === null) child.kill('SIGKILL'); };
  process.once('exit', orphan);
  async function up() {
    child = await launch();
    child.stdout.on('data', chunk => output.push(String(chunk)));
    child.stderr.on('data', chunk => output.push(String(chunk)));
    exited = new Promise(done => child.once('exit', done));
    for (let i = 0; ; i++) {
      try { if ((await fetch(base + '/api/auth')).status < 500) break; } catch {}
      if (child.exitCode !== null || i > 300) throw Error(`gateway did not start:\n${output.join('')}`);
      await new Promise(done => setTimeout(done, 100));
    }
  }
  async function down() {
    if (child.exitCode === null) { child.kill('SIGTERM'); await Promise.race([exited, new Promise(done => setTimeout(done, 5000))]); }
    if (child.exitCode === null) { child.kill('SIGKILL'); await exited; }
  }
  /** Ends it as a crash or a power cut does: at once, with nothing said or saved. */
  async function kill() { if (child.exitCode === null) child.kill('SIGKILL'); await exited; }
  await up();
  return {
    base, home, workspace, token: TOKEN, output,
    /** The same gateway again: its address, its state, and pages left open on it. */
    async restart() { await down(); await up(); },
    /** Its two halves, for what happens while it is away. */
    down, up, kill,
    /** What it runs from the next start on: `build` with the page built into it, or without one this build. */
    become(build) { server = build ?? BUILT; extra = build ? { TENDLY_WEB_DIR: undefined } : {}; },
    async stop() {
      process.off('exit', orphan);
      await down();
      if (!process.env.TENDLY_E2E_KEEP) await rm(home, { recursive: true, force: true });
    },
  };
}

/**
 * A headless browser signed in to `gateway`. It never takes a window: the
 * suite runs while the person keeps working. `TENDLY_E2E_CHROME` names
 * another Chrome-compatible executable. `launch` and `context` add to
 * Playwright's own options (scrollbars shown, a touch screen).
 */
export async function openBrowser(gateway, viewport = { width: 1600, height: 1000 }, { launch = {}, context: contextOptions = {} } = {}) {
  const executablePath = process.env.TENDLY_E2E_CHROME ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
  const browser = await chromium.launch({ headless: true, executablePath, ...launch });
  const context = await browser.newContext({ viewport, locale: 'zh-CN', ...contextOptions });
  const errors = [];
  const headers = { 'X-Tendly-Client': 'web' };
  const login = await context.request.post(gateway.base + '/api/auth', { headers, data: { token: gateway.token } });
  if (!login.ok()) throw Error(`sign-in failed: ${login.status()} ${await login.text()}`);
  /** The gateway's HTTP API, as the page calls it. */
  async function api(path, data, method = data === undefined ? 'GET' : 'POST') {
    const response = await context.request.fetch(gateway.base + '/api' + path, { method, headers, data });
    const text = await response.text();
    if (!response.ok()) throw Error(`${method} ${path}: ${response.status()} ${text}`);
    return text ? JSON.parse(text) : undefined;
  }
  async function newPage() {
    const page = await context.newPage();
    page.on('pageerror', error => errors.push(error.message));
    // A failed request is named by its URL; the console line that repeats it says less.
    page.on('console', message => { if (message.type() === 'error' && !message.text().startsWith('Failed to load resource')) errors.push(message.text()); });
    page.on('response', response => { if (response.status() >= 400) errors.push(`${response.status()} ${response.request().method()} ${new URL(response.url()).pathname}`); });
    return page;
  }
  /** Between tests: pages from the last one closed, its errors forgotten. A page left open keeps saving the canvas. */
  async function reset() { for (const page of context.pages()) await page.close(); errors.length = 0; }
  return { browser, context, api, newPage, reset, errors, close: () => browser.close() };
}

/** A pane showing `session` on the canvas. */
export function paneFor(id, session) {
  return { type: 'pane', id, kind: session.provider === 'terminal' ? 'terminal' : 'agent_chat', title: session.title, metadata: { workspace_id: session.workspace_id, session_id: session.id } };
}
/** Panes side by side, left to right. */
export function row(...panes) {
  return panes.reduceRight((second, first, index) => ({ type: 'split', id: `row-${index}`, direction: 'horizontal', ratio: 1 / (panes.length - index), first, second }));
}
/** Replaces the canvas with `root`, as a saved layout the page loads. */
export async function setLayout(api, root) {
  const prior = await api('/canvas/layout');
  await api('/canvas/layout', { expected_revision: prior.revision, layout: { version: 1, root } }, 'PUT');
}
/** Models for the endpoints below, listed on this machine: a client's default endpoint is on the network. */
let catalog;
export function modelCatalog() {
  catalog ??= new Promise((done, fail) => {
    const server = createHttpServer((_, response) => response.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify({ data: [{ id: 'fixture-model' }] })));
    server.on('error', fail).listen(0, '127.0.0.1', () => done(`http://127.0.0.1:${server.address().port}`)).unref();
  });
  return catalog;
}
/** The endpoint `provider` runs on, made the first time it is asked for: no client but a terminal starts without one, and Pi has to be told its models. */
const endpoints = new WeakMap();
export function endpointFor(api, provider) {
  if (!endpoints.has(api)) endpoints.set(api, new Map());
  const made = endpoints.get(api);
  if (!made.has(provider)) made.set(provider, modelCatalog().then(endpoint_url => api('/endpoint-profiles', { name: `${provider} fixture`, provider, endpoint_url, ...(provider === 'pi' && { models: ['fixture-model'] }), environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } } })));
  return made.get(provider);
}
/** A session the way the page makes one. */
export async function createSession(api, workspaceId, { provider, ...rest }) {
  const endpoint = provider === 'terminal' ? {} : { endpoint_profile_id: (await endpointFor(api, provider)).id };
  return api(`/workspaces/${workspaceId}/sessions`, { provider, ...endpoint, ...rest });
}
/** A workspace on the gateway's fixture repository, and sessions in it. */
export async function seed(api, gateway, providers) {
  const workspace = await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const sessions = [];
  for (const provider of providers) {
    const session = await createSession(api, workspace.id, { provider, title: `${provider} e2e`, ...(provider === 'terminal' ? {} : { interaction_mode: 'structured' }) });
    // The page starts a terminal it creates; one made here is started here.
    // A conversation starts when its composer is first used.
    if (provider === 'terminal') await api(`/sessions/${session.id}/start`, {});
    sessions.push(session);
  }
  return { workspace, sessions };
}
/**
 * Types `text` into a conversation pane and sends it. Focusing the composer
 * starts a stopped client; Enter is pressed once the send button takes it.
 */
export async function sendMessage(page, paneId, text) {
  const pane = page.locator(`[data-pane-id="${paneId}"]`);
  const input = pane.locator('textarea[data-pane-input]');
  await input.click(); await input.fill(text);
  await pane.locator('button.chat-send:not(.chat-stop):not([disabled])').waitFor();
  await input.press('Enter');
}
/** What the conversation error banner says, if anything. */
export async function chatError(page, paneId) {
  const banner = page.locator(`[data-pane-id="${paneId}"] .chat-alert`);
  return await banner.count() ? (await banner.first().innerText()).trim() : '';
}
/** Waits until `check` holds, polling; fails after `ms`. */
export async function until(check, ms = 10000, what = 'condition') {
  const deadline = Date.now() + ms;
  while (!(await check())) {
    if (Date.now() > deadline) throw Error(`timed out waiting for ${what}`);
    await new Promise(done => setTimeout(done, 100));
  }
}
