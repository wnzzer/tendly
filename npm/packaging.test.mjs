import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdtemp, mkdir, rm, readFile, writeFile, readdir, stat } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '..');
const read = (file) => readFile(path.join(here, file), 'utf8');

/** Build the packages from stand-in tarballs shaped like the release ones. */
async function build(version, targets) {
  const dir = await mkdtemp(path.join(tmpdir(), 'ad-npm-test-'));
  const tarballs = path.join(dir, 'tarballs');
  await mkdir(tarballs, { recursive: true });
  for (const triple of targets) {
    const name = `tendly-${version}-${triple}`;
    const staged = path.join(dir, 'stage', name);
    await mkdir(staged, { recursive: true });
    const binary = triple.includes('windows') ? 'tendly-server.exe' : 'tendly-server';
    await writeFile(path.join(staged, binary), `#!/bin/sh\necho ${triple}\n`);
    await writeFile(path.join(staged, 'README.md'), '');
    // Relative paths: GNU tar reads the `C:` of a Windows path as a remote host.
    execFileSync('tar', ['czf', path.join('tarballs', `${name}.tar.gz`), '-C', 'stage', name], { cwd: dir });
  }
  const out = path.join(dir, 'out');
  execFileSync('node', [path.join(here, 'build-packages.mjs'), version, tarballs, out], { stdio: 'pipe' });
  return { dir, out };
}

// The shim maps a platform to a package name; the build script decides which
// packages exist. Nothing links them at runtime, so a target added to one and
// not the other publishes a release that simply cannot resolve on that machine
// — and only on that machine, which is the kind of gap CI never sees.
test('the shim and the build script agree on the set of platforms', async () => {
  const shim = await read('shim.cjs');
  const builder = await read('build-packages.mjs');

  const shimKeys = [...shim.matchAll(/'([a-z0-9]+-[a-z0-9]+)':\s*'@wnzzer\/tendly-([a-z0-9-]+)'/g)];
  assert.ok(shimKeys.length >= 4, 'shim declares a platform table');
  for (const [, key, pkgSuffix] of shimKeys) {
    assert.equal(key, pkgSuffix, `shim maps ${key} to a package named for a different platform`);
  }

  const builderKeys = [...builder.matchAll(/key:\s*'([a-z0-9-]+)'/g)].map(([, key]) => key);
  assert.deepEqual(
    new Set(shimKeys.map(([, key]) => key)),
    new Set(builderKeys),
    'shim platform table and build targets have drifted apart',
  );
});

test('a built release installs as one coherent set', async (t) => {
  const version = '9.9.9';
  const triples = [
    'aarch64-apple-darwin',
    'x86_64-apple-darwin',
    'x86_64-unknown-linux-musl',
    'aarch64-unknown-linux-musl',
    'x86_64-pc-windows-msvc',
  ];
  const { dir, out } = await build(version, triples);
  t.after(() => rm(dir, { recursive: true, force: true }));

  const manifest = async (pkg) => JSON.parse(await readFile(path.join(out, pkg, 'package.json'), 'utf8'));
  const main = await manifest('tendly');
  const order = (await readFile(path.join(out, 'publish-order.txt'), 'utf8')).trim().split('\n');

  // An optional dependency npm cannot find is skipped in silence, so a name or
  // version that does not match a package actually built degrades into the
  // "is not installed" path for every user rather than failing the publish.
  const built = (await readdir(out, { withFileTypes: true }))
    .filter((entry) => entry.isDirectory() && entry.name !== 'tendly')
    .map((entry) => `@wnzzer/${entry.name}`);
  assert.deepEqual(new Set(Object.keys(main.optionalDependencies)), new Set(built));
  for (const [name, range] of Object.entries(main.optionalDependencies)) {
    assert.equal(range, version, `${name} must be pinned exactly, not to a range`);
  }

  // npm reads os/cpu before fetching. Getting them wrong either starves a
  // supported machine or hands it a binary for another architecture.
  for (const [platform, arch] of [
    ['darwin', 'arm64'],
    ['darwin', 'x64'],
    ['linux', 'x64'],
    ['linux', 'arm64'],
    ['win32', 'x64'],
  ]) {
    const pkg = await manifest(`tendly-${platform}-${arch}`);
    assert.deepEqual(pkg.os, [platform]);
    assert.deepEqual(pkg.cpu, [arch]);
    assert.equal(pkg.version, version);
    // The main package must stay small and carry no binary of its own.
    assert.ok(!('optionalDependencies' in pkg));
  }

  // The registry must know every dependency before the package that names them.
  assert.equal(order.at(-1), 'tendly', 'the main package publishes last');
  assert.equal(new Set(order).size, order.length, 'no package is published twice');
  assert.equal(order.length, built.length + 1);

  // The binary embeds the web bundle, which embeds MIT-licensed brand vectors.
  // Publishing is redistribution, and that licence requires the notice to come
  // along; shipping only our own LICENSE would leave the obligation unmet.
  for (const pkg of ['tendly', 'tendly-darwin-arm64']) {
    const files = await readdir(path.join(out, pkg));
    assert.ok(files.includes('THIRD-PARTY-NOTICES.md'), `${pkg} omits the third-party notice`);
    assert.ok(files.includes('LICENSE'));
    assert.deepEqual(
      (await manifest(pkg)).files.filter((entry) => entry.endsWith('.md') || entry === 'LICENSE').sort(),
      pkg.includes('-') ? ['LICENSE', 'THIRD-PARTY-NOTICES.md'] : ['LICENSE', 'README.md', 'THIRD-PARTY-NOTICES.md'],
      `${pkg} would not actually publish the files on disk`,
    );
  }

  // An un-executable binary installs fine and fails at first use.
  const mode = await stat(path.join(out, 'tendly-darwin-arm64', 'bin', 'tendly-server'));
  // Windows has no execute bit to check; there the file runs by its extension,
  // so its package must carry the .exe name the shim asks for.
  if (process.platform !== 'win32') assert.equal(mode.mode & 0o111, 0o111, 'the binary must be executable for all');
  await stat(path.join(out, 'tendly-win32-x64', 'bin', 'tendly-server.exe'));

  // The path the shim computes from the resolved manifest.
  assert.ok((await read('shim.cjs')).includes("path.join(path.dirname(manifest), 'bin', BINARY)"));
  assert.deepEqual(main.bin, { tendly: 'bin/tendly.js' });
});

// npm inherits stdin. A loop fed by `done < list` hands it the remaining
// package names, so one npm subcommand that reads stdin ends the loop early and
// publishes a subset — with a zero exit status, since every command in it
// succeeded. Verified against a stub npm: the piped form published 1 of 5.
test('the publish loop does not feed the package list to npm on stdin', async () => {
  const workflow = await readFile(path.join(root, '.github/workflows/release.yml'), 'utf8');
  const step = workflow.slice(workflow.indexOf('name: Publish'));
  assert.doesNotMatch(step, /done\s*<\s*dist-npm\/publish-order\.txt/, 'list is piped into the loop');
  assert.match(step, /read -r -d '' -a packages < dist-npm\/publish-order\.txt/, 'list must be read before looping');
  // npm reads an argument shaped like owner/repo as a GitHub shorthand, so
  // `npm publish dist-npm/tendly-darwin-arm64` fetches over ssh and dies on
  // a public key rather than publishing the directory sitting right there.
  assert.match(step, /npm publish "\.\/dist-npm\//, 'the publish path needs a ./ prefix to stay a path');
  // A dry run skips authentication entirely, so the credential is the one part
  // it cannot cover unless the job checks it outright.
  assert.match(step, /npm whoami/, 'the job must prove its credential in dry runs too');
  for (const call of step.match(/npm (view|publish)[^\n]*/g) ?? []) {
    assert.match(call, /<\/dev\/null/, `npm call must not inherit stdin: ${call.trim()}`);
  }
});

// Publishing exits 0 on "already published", and a mirror or dist-tag can name
// a version whose platform package is missing. The only answer that counts is
// the official registry's, asked per package and per exact version.
test('a tag publish is read back from the official registry, package by package', async () => {
  const workflow = await readFile(path.join(root, '.github/workflows/release.yml'), 'utf8').then(
    // A Windows checkout may hold CRLF; the patterns below are written for LF.
    (text) => text.replace(/\r\n/g, '\n'),
  );
  const step = workflow.slice(workflow.indexOf('name: Verify on the official registry'));
  const verify = step.slice(0, step.indexOf('\n  publish:'));
  assert.match(verify, /if: steps\.version\.outputs\.dry_run == ''/, 'a dry run publishes nothing to look for');
  assert.match(verify, /bash npm\/wait-for-registry\.sh "\$\{packages\[@\]\}"/, 'all six packages are read back');
  // The window covers a slow registry sync (0.1.151 showed a platform package after about 8 minutes).
  const window = Number(workflow.match(/WINDOW_SECONDS: '(\d+)'/)?.[1]);
  assert.ok(window >= 15 * 60, 'the window outlasts the usual registry sync delay');
  assert.match(workflow, /POLL_SECONDS: '15'/);
  const wait = (await read('wait-for-registry.sh')).replace(/\r\n/g, '\n');
  assert.match(wait, /npm view "\$\{name\}@\$\{VERSION\}" version --registry https:\/\/registry\.npmjs\.org\/ <\/dev\/null/);
  assert.doesNotMatch(wait.replace(/^\s*#.*$/gm, ""), /dist-tag|@latest/);
});

test('the published version always matches the workspace it was built from', async () => {
  const cargo = await readFile(path.join(root, 'Cargo.toml'), 'utf8');
  const version = cargo.match(/^version = "([^"]+)"/m)[1];
  const workflow = await readFile(path.join(root, '.github/workflows/release.yml'), 'utf8');
  // The job derives the version from Cargo.toml and refuses a tag that disagrees,
  // so a mistyped tag cannot put a wrong version on the registry permanently.
  assert.match(workflow, /does not match Cargo\.toml version/);
  // Publishing cannot be undone, so the job must be exercisable without doing
  // it: only a tag push omits --dry-run.
  assert.match(workflow, /GITHUB_EVENT_NAME\}" = "push".*GITHUB_REF_TYPE\}" = "tag"/);
  assert.match(workflow, /dry_run=--dry-run/);
  assert.match(workflow, /npm publish "\.\/dist-npm\/\$\{pkg\}" --access public \$\{DRY_RUN:\+--dry-run --tag ci-dry-run\}/);
  assert.ok(/^\d+\.\d+\.\d+/.test(version), `Cargo version ${version} is not publishable as-is`);
});

// The steps below are run as the workflow has them, against a stand-in npm.

/** The script of one step of release.yml. */
async function stepScript(name) {
  const workflow = (await readFile(path.join(root, '.github/workflows/release.yml'), 'utf8')).replace(/\r\n/g, '\n');
  const step = workflow.slice(workflow.indexOf(`- name: ${name}\n`));
  const lines = step.slice(step.indexOf('        run: |\n')).split('\n').slice(1);
  const end = lines.findIndex((line) => line !== '' && !line.startsWith(' '.repeat(10)));
  return lines
    .slice(0, end)
    .map((line) => line.slice(10))
    .join('\n');
}

const PLATFORMS = ['darwin-arm64', 'darwin-x64', 'linux-x64', 'linux-arm64', 'win32-x64'].map((key) => `tendly-${key}`);
const ALL = [...PLATFORMS, 'tendly'];

// `$STATE/published/<pkg>` marks an upload; `$STATE/hidden/<pkg>` holds how many
// more lookups miss it. Every call is appended to `$STATE/log`.
const FAKE_NPM = `#!/usr/bin/env bash
case "$1" in
  whoami) echo tester ;;
  view)
    pkg=\${2#@wnzzer/}; pkg=\${pkg%@*}
    [[ -e "$STATE/published/$pkg" ]] || { echo "view $pkg missing" >> "$STATE/log"; exit 1; }
    left=$(cat "$STATE/hidden/$pkg" 2>/dev/null || echo 0)
    if (( left > 0 )); then
      echo $((left - 1)) > "$STATE/hidden/$pkg"
      echo "view $pkg missing" >> "$STATE/log"
      exit 1
    fi
    echo "view $pkg visible" >> "$STATE/log"
    echo "$VERSION"
    ;;
  publish)
    pkg=\${2#./dist-npm/}
    echo "publish $pkg $*" >> "$STATE/log"
    [[ " $* " == *" --dry-run "* ]] && exit 0
    if [[ -e "$STATE/published/$pkg" ]]; then
      echo "npm error You cannot publish over the previously published versions: $VERSION." >&2
      exit 1
    fi
    : > "$STATE/published/$pkg"
    ;;
esac
`;

async function registry(t, { published = [], hidden = {} } = {}) {
  const dir = await mkdtemp(path.join(tmpdir(), 'ad-publish-test-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const state = path.join(dir, 'state');
  for (const sub of ['bin', 'npm', 'state/published', 'state/hidden', ...ALL.map((pkg) => `dist-npm/${pkg}`)]) {
    await mkdir(path.join(dir, sub), { recursive: true });
  }
  await writeFile(path.join(dir, 'dist-npm/publish-order.txt'), `${ALL.join('\n')}\n`);
  for (const pkg of ALL) await writeFile(path.join(dir, 'dist-npm', pkg, 'package.json'), '{"version":"9.9.9"}');
  await writeFile(path.join(dir, 'npm/wait-for-registry.sh'), await read('wait-for-registry.sh'));
  await writeFile(path.join(dir, 'bin/npm'), FAKE_NPM, { mode: 0o755 });
  for (const pkg of published) await writeFile(path.join(state, 'published', pkg), '');
  for (const [pkg, misses] of Object.entries(hidden)) {
    await writeFile(path.join(state, 'hidden', pkg), `${misses}\n`);
  }

  return async (step, env = {}) => {
    await writeFile(path.join(state, 'log'), '');
    const result = spawnSync('bash', ['-e', '-c', await stepScript(step)], {
      cwd: dir,
      encoding: 'utf8',
      timeout: 25000,
      env: {
        ...process.env,
        PATH: `${path.join(dir, 'bin')}${path.delimiter}${process.env.PATH}`,
        STATE: state,
        VERSION: '9.9.9',
        DRY_RUN: '',
        WINDOW_SECONDS: '20',
        POLL_SECONDS: '0.05',
        ...env,
      },
    });
    const log = (await readFile(path.join(state, 'log'), 'utf8')).split('\n').filter(Boolean);
    const sent = log.filter((line) => line.startsWith('publish ')).map((line) => line.split(' ')[1]);
    return { status: result.status, output: result.stdout + result.stderr, log, sent };
  };
}

// The runner is Linux; a Windows checkout has no bash to rely on.
const shell = { skip: process.platform === 'win32' };

test('the main package is published only after every platform package is visible', shell, async (t) => {
  const run = await registry(t, { hidden: { 'tendly-linux-x64': 3, 'tendly-win32-x64': 1 } });
  const { status, output, log, sent } = await run('Publish');
  assert.equal(status, 0, output);
  assert.deepEqual(sent.slice(0, -1).sort(), [...PLATFORMS].sort());
  assert.equal(sent.at(-1), 'tendly');
  const main = log.findIndex((line) => line.startsWith('publish tendly '));
  for (const pkg of PLATFORMS) {
    const seen = log.indexOf(`view ${pkg} visible`);
    assert.ok(seen >= 0 && seen < main, `${pkg} was not seen before the main package went out`);
  }

  const verified = await run('Verify on the official registry');
  assert.equal(verified.status, 0, verified.output);
  for (const pkg of ALL) assert.ok(verified.log.includes(`view ${pkg} visible`), `${pkg} was not read back`);
});

test('a platform package that never appears fails the step and holds back the main one', shell, async (t) => {
  const run = await registry(t, { hidden: { 'tendly-linux-x64': 100000 } });
  const { status, output, sent } = await run('Publish', { WINDOW_SECONDS: '1' });
  assert.equal(status, 1, output);
  assert.ok(!sent.includes('tendly'), 'the main package went out');
  assert.match(output, /::error::@wnzzer\/tendly-linux-x64@9\.9\.9 is still not on registry\.npmjs\.org/);
  assert.doesNotMatch(output, /::error::@wnzzer\/tendly-darwin/);

  // Rerun while it is still missing: npm refuses the second upload, the step
  // goes on waiting for it, and the main package still stays back.
  const early = await run('Publish', { WINDOW_SECONDS: '1' });
  assert.equal(early.status, 1, early.output);
  assert.deepEqual(early.sent, ['tendly-linux-x64']);
});

test('a rerun skips what is already published and finishes the release', shell, async (t) => {
  const run = await registry(t, { published: PLATFORMS });
  const { status, output, sent } = await run('Publish');
  assert.equal(status, 0, output);
  assert.deepEqual(sent, ['tendly']);
});

test('a rerun finishes when an upload becomes visible only after being refused', shell, async (t) => {
  const run = await registry(t, { published: PLATFORMS, hidden: { 'tendly-linux-x64': 2 } });
  const { status, output, sent } = await run('Publish');
  assert.equal(status, 0, output);
  assert.deepEqual(sent, ['tendly-linux-x64', 'tendly']);
});

test('a dry run publishes nothing and waits for nothing', shell, async (t) => {
  const run = await registry(t);
  const { status, output, log, sent } = await run('Publish', {
    DRY_RUN: '--dry-run',
    GITHUB_RUN_ID: '1',
    GITHUB_RUN_ATTEMPT: '1',
  });
  assert.equal(status, 0, output);
  assert.equal(sent.length, ALL.length);
  assert.equal(sent.at(-1), 'tendly');
  assert.ok(log.every((line) => !line.startsWith('view ')), 'a dry run looked for a package');
});
