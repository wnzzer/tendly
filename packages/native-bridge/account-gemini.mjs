// Antigravity owns sign-in and knows where its credentials are stored. Its
// non-interactive `usage` command reads quota without starting a conversation.
import { spawnNative as spawn } from './native-spawn.mjs';
import { mkdtemp, readFile, rm, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { clean, noCapabilities } from './account-common.mjs';

const MAX_OUTPUT = 64 * 1024;
const QUOTA_TIMEOUT = 45000;

// Only these fixed messages may cross the bridge. agy can put account data
// in its diagnostics, and filesystem errors can expose private paths.
class QuotaError extends Error {}

/** Older agy needs a local sign-in before running the print-mode quota command. */
async function legacySignIn(home) {
  try {
    const raw = await readFile(join(home, 'antigravity-cli', 'antigravity-oauth-token'), 'utf8');
    if (raw.length > MAX_OUTPUT) return { signedIn: false };
    const stored = JSON.parse(raw);
    const signedIn = !!stored && typeof stored === 'object' && !!stored.token && typeof stored.token === 'object';
    return { signedIn, email: signedIn ? clean(stored.id_token_email, 200) : undefined };
  } catch (error) {
    if (error?.code === 'ENOENT') return { signedIn: false };
    throw new QuotaError('The legacy Antigravity sign-in file could not be read.');
  }
}

const WINDOWS = [
  { match: /five.?hour/i, kind: 'five_hour', minutes: 300, slot: 'primary' },
  { match: /week/i, kind: 'weekly', minutes: 10080, slot: 'secondary' },
];

/**
 * `agy usage` and the old `/quota` command print one window per line: the model group, the window,
 * what is left of it and when it resets, tab-separated:
 * `Gemini Models<TAB>Five Hour Limit Remaining<TAB>99%<TAB>2026-11-25T16:14:10Z`.
 * The first group, agy's own Gemini models, fills the account's two windows;
 * the Claude and GPT models it also serves are limited separately and not shown.
 */
export function parseQuota(output) {
  const groups = new Map();
  for (const line of String(output).split('\n')) {
    const [group, label, left, reset] = line.split('\t').map(field => field?.trim());
    const window = WINDOWS.find(w => w.match.test(label ?? ''));
    const remaining = Number.parseFloat(left ?? '');
    if (!group || !window || !Number.isFinite(remaining) || remaining < 0 || remaining > 100) continue;
    const resets = Date.parse(reset ?? '');
    if (!groups.has(group)) groups.set(group, {});
    groups.get(group)[window.slot] = {
      used_percent: Math.round((100 - remaining) * 100) / 100,
      window_minutes: window.minutes,
      window_kind: window.kind,
      // A window not yet started reports the epoch itself as its reset time.
      ...(Number.isFinite(resets) && resets > 0 ? { resets_at: Math.floor(resets / 1000) } : {}),
    };
  }
  const [first] = groups.values();
  return first ?? {};
}

/**
 * agy finds its home only as `$HOME/.gemini`, so a home other than the host's
 * is reached through a scratch HOME whose `.gemini` is that directory.
 */
async function withHome(job, env, run) {
  if (!job.config_env) return run(env);
  const home = await mkdtemp(join(tmpdir(), 'tendly-gemini-'));
  try {
    await symlink(job.config_dir, join(home, '.gemini'));
    return await run({ ...env, HOME: home });
  } finally { await rm(home, { recursive: true, force: true }); }
}

/** @returns {Promise<{output: string, diagnostic: string, code: number | null}>} */
function runQuota(job, args, env, cwd, signal, timeout) {
  return new Promise((resolveQuota, rejectQuota) => {
    let output = '', diagnostic = '';
    const child = spawn(job.program || 'agy', args, { cwd, env, stdio: ['ignore', 'pipe', 'pipe'] });
    const finish = () => { clearTimeout(timer); signal?.removeEventListener('abort', abort); };
    const timer = setTimeout(() => {
      child.kill('SIGKILL');
      finish();
      rejectQuota(new QuotaError('agy did not answer within 45 seconds; it may not be able to reach Google.'));
    }, timeout);
    const abort = () => child.kill('SIGKILL');
    signal?.addEventListener('abort', abort, { once: true });
    if (signal?.aborted) abort();
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', chunk => { output += chunk; if (output.length > MAX_OUTPUT) abort(); });
    child.stderr.on('data', chunk => { diagnostic += chunk; if (diagnostic.length > MAX_OUTPUT) abort(); });
    child.once('error', () => { finish(); rejectQuota(new QuotaError('Native Antigravity client (agy) is unavailable.')); });
    child.once('close', code => {
      finish();
      if (output.length > MAX_OUTPUT || diagnostic.length > MAX_OUTPUT) {
        rejectQuota(new QuotaError('agy exceeded the account usage output limit.'));
      } else {
        resolveQuota({ output, diagnostic, code });
      }
    });
  });
}

/** @param {any} job @param {{ emit?: (event: object) => void, env?: Record<string, string|undefined>, signal?: AbortSignal }} options */
export async function geminiAccount(job, { emit = () => {}, env, signal }) {
  const capabilities = { ...noCapabilities(), usage: true };
  /** @type {Record<string, any>} */
  let view;
  const usage = availability => ({ availability, source: 'agy_quota' });
  const signedOut = () => ({ status: 'signed_out', error: 'Antigravity is signed out. Sign in with agy, then refresh official status.', usage: usage('not_reported') });
  try {
    view = await withHome(job, env, async home => {
      const cwd = home.HOME ?? job.config_dir;
      const deadline = Date.now() + QUOTA_TIMEOUT;
      let result = await runQuota(job, ['usage'], home, cwd, signal, QUOTA_TIMEOUT);
      let email;
      if (result.code === 1 && /^(?:Error:\s*)?unknown subcommand: usage\s*$/im.test(result.diagnostic)) {
        const legacy = await legacySignIn(job.config_dir);
        if (!legacy.signedIn) return signedOut();
        email = legacy.email;
        result = await runQuota(job, ['-p', '/quota'], home, cwd, signal, deadline - Date.now());
      }
      // Match only agy's explicit sign-in instruction. Transport and other
      // failures do not establish anything about the account's sign-in.
      if (result.code === 1 && /^(?:Error:\s*)?Please sign in to view account usage\./im.test(result.diagnostic)) {
        return signedOut();
      }
      if (result.code !== 0) {
        throw new QuotaError(`agy usage exited with ${result.code ?? 'a signal'}; see agy's log under antigravity-cli.`);
      }
      const limits = parseQuota(result.output);
      if (!Object.keys(limits).length) {
        return { status: 'error', error: 'agy did not report account quota.', usage: usage('not_reported') };
      }
      return { status: 'signed_in', ...(email ? { email } : {}), limits, usage: usage('available') };
    });
  } catch (cause) {
    const error = cause instanceof QuotaError ? cause.message : 'agy could not read this account’s quota.';
    view = { status: 'error', error, usage: usage('query_failed') };
  }
  view = { ...view, checked_at: new Date().toISOString(), capabilities };
  emit({ type: 'view', view }); return view;
}
