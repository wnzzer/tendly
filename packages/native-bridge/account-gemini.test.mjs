import test from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, mkdir, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { geminiAccount, parseQuota } from "./account-gemini.mjs";
import { geminiSession } from "./history-gemini.mjs";

test("agy's quota fills the account's windows from its Gemini models", () => {
  const limits = parseQuota(
    [
      "Gemini Models\tWeekly Limit Remaining\t100%\t2026-12-02T11:14:10Z",
      "Gemini Models\tFive Hour Limit Remaining\t75%\t2026-11-25T16:14:10Z",
      "Claude and GPT models\tWeekly Limit Remaining\t40%\t2026-11-26T12:55:41Z",
      "Claude and GPT models\tFive Hour Limit Remaining\t100%\t2026-11-25T16:19:58Z",
      "not a quota line",
    ].join("\n"),
  );
  assert.deepEqual(limits.primary, {
    used_percent: 25,
    window_minutes: 300,
    window_kind: "five_hour",
    resets_at: Date.parse("2026-11-25T16:14:10Z") / 1000,
  });
  assert.equal(limits.secondary.used_percent, 0);
  assert.equal(limits.secondary.window_kind, "weekly");
  assert.deepEqual(parseQuota(""), {});
});

test("a window agy has not started reports no reset time rather than 1970", () => {
  const limits = parseQuota(
    [
      "Gemini Models\tWeekly Limit Remaining\t23%\t2026-12-08T06:23:25Z",
      "Gemini Models\tFive Hour Limit Remaining\t100%\t1970-01-01T00:00:00Z",
    ].join("\n"),
  );
  assert.equal(limits.primary.used_percent, 0);
  assert.equal(limits.primary.resets_at, undefined);
  assert.equal(limits.secondary.used_percent, 77);
});

test("agy usage determines sign-in even without a legacy token file", { skip: process.platform === "win32" }, async () => {
  const home = await realpath(await mkdtemp(join(tmpdir(), "tendly-gemini-account-")));
  try {
    const program = join(home, "agy");
    await writeFile(program, `#!/bin/sh
[ "$*" = usage ] || exit 3
[ "$HOME" = "$PWD" ] || exit 4
[ "$HTTPS_PROXY" = http://127.0.0.1:7890 ] || exit 5
case "$FIXTURE" in
  success) printf 'Gemini Models\\tFive Hour Limit Remaining\\t75%%\\t1970-01-01T00:00:00Z\\n';;
  signed_out) echo 'Error: Please sign in to view account usage. Launch the CLI without arguments to sign in.' >&2; exit 1;;
  offline) echo 'Error: proxy refused connection, diagnostic=private-account-data' >&2; exit 1;;
  empty) echo 'No usage report';;
esac
`, { mode: 0o700 });
    const run = (action, fixture) => geminiAccount({ action, config_dir: home, program }, {
      env: { ...process.env, HOME: home, HTTPS_PROXY: "http://127.0.0.1:7890", FIXTURE: fixture },
    });
    for (const action of ["read", "usage"]) {
      const signedIn = await run(action, "success");
      assert.equal(signedIn.status, "signed_in");
      assert.equal(signedIn.usage.availability, "available");
      assert.equal(signedIn.limits.primary.used_percent, 25);

      const signedOut = await run(action, "signed_out");
      assert.equal(signedOut.status, "signed_out");
      assert.match(signedOut.error, /Sign in with agy/);

      const failed = await run(action, "offline");
      assert.equal(failed.status, "error");
      assert.equal(failed.usage.availability, "query_failed");
      assert.match(failed.error, /exited with 1/);
      assert.ok(!JSON.stringify(failed).includes("private-account-data"));

      const empty = await run(action, "empty");
      assert.equal(empty.status, "error");
      assert.equal(empty.usage.availability, "not_reported");
    }
  } finally {
    await rm(home, { recursive: true, force: true });
  }
});

test("a listed conversation has a workspace and steps, and is neither internal nor in the cloud", () => {
  // A path of this platform's own, which on Windows carries a drive.
  const work = resolve("/work");
  const row = { ID: "c-1", WorkspaceURIs: [pathToFileURL(work).href], NumSteps: 2, UpdatedAt: "2026-11-25T00:00:00Z" };
  assert.deepEqual(geminiSession(row), { id: "c-1", cwd: work, time: Date.parse("2026-11-25T00:00:00Z") });
  assert.equal(geminiSession({ ...row, NumSteps: 0 }), undefined);
  assert.equal(geminiSession({ ...row, WorkspaceURIs: [] }), undefined);
  assert.equal(geminiSession({ ...row, Cloud: true }), undefined);
});

test("older agy uses /quota only when its usage command is unavailable and its file shows a sign-in", { skip: process.platform === "win32" }, async () => {
  const home = await mkdtemp(join(tmpdir(), "tendly-gemini-quota-"));
  try {
    const program = join(home, "agy");
    await writeFile(program, `#!/bin/sh
case "$*" in
  usage) echo 'Error: unknown subcommand: usage' >&2; exit 1;;
  '-p /quota') printf 'Gemini Models\\tFive Hour Limit Remaining\\t60%%\\t1970-01-01T00:00:00Z\\n';;
  *) exit 2;;
esac
`, { mode: 0o700 });
    const run = () => geminiAccount({ action: "usage", config_dir: home, program }, { env: process.env });
    assert.equal((await run()).status, "signed_out");
    await mkdir(join(home, "antigravity-cli"));
    await writeFile(
      join(home, "antigravity-cli", "antigravity-oauth-token"),
      JSON.stringify({ token: { access_token: "secret" }, id_token_email: "a@example.com" }),
    );
    const view = await run();
    assert.equal(view.status, "signed_in");
    assert.equal(view.email, "a@example.com");
    assert.equal(view.limits.primary.used_percent, 40);
    assert.ok(!JSON.stringify(view).includes("secret"));
  } finally {
    await rm(home, { recursive: true, force: true });
  }
});
