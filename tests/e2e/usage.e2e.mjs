import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { openBrowser, startGateway, until } from "./harness.mjs";

test("usage defaults to today on each visit and renders without waiting for allowance", async t => {
  const gateway = await startGateway();
  const browser = await openBrowser(gateway);
  const allowance = Promise.withResolvers();
  const olderReport = Promise.withResolvers();
  const olderStarted = Promise.withResolvers();
  const olderFinished = Promise.withResolvers();
  t.after(async () => {
    allowance.resolve();
    olderReport.resolve();
    await browser.close();
    await gateway.stop();
  });

  const page = await browser.newPage();
  const now = new Date();
  now.setHours(15, 30, 45, 600);
  await page.clock.setFixedTime(now);
  const { from, to, tz } = await page.evaluate(() => {
    const now = new Date();
    const midnight = new Date(now);
    midnight.setHours(0, 0, 0, 0);
    const readingSecond = new Date(now);
    readingSecond.setMilliseconds(1000);
    return { from: midnight.getTime() / 1000, to: readingSecond.getTime() / 1000, tz: -now.getTimezoneOffset() };
  });

  let allowanceRequests = 0;
  const reports = [];
  await page.route("**/api/usage/allowance", async route => {
    allowanceRequests++;
    await allowance.promise;
    await route.fulfill({ json: [] }).catch(() => {});
  });
  await page.route("**/api/usage?*", async route => {
    const query = new URL(route.request().url()).searchParams;
    const start = Number(query.get("from"));
    reports.push(Object.fromEntries(query));
    const response = await route.fetch();
    const report = await response.json();
    const hold = start !== from && to - start < 8 * 86400;
    if (hold) {
      olderStarted.resolve();
      await olderReport.promise;
    }
    // Distinguish the three responses, even though the isolated gateway has no client logs.
    report.totals.total = start === from ? 100 : hold ? 700 : 300;
    try {
      await route.fulfill({ response, json: report });
    } catch (error) {
      if (!hold) throw error;
    } finally {
      if (hold) olderFinished.resolve();
    }
  });

  const ranges = page.locator(".usage .filter-row").first();
  const selected = ranges.locator('button[aria-pressed="true"]');
  const total = page.locator(".usage .tiles .tile").nth(1).locator("strong");
  await page.goto(gateway.base + "/usage");
  await total.waitFor();
  assert.equal(await selected.innerText(), "今天");
  assert.deepEqual(reports[0], {
    from: String(from),
    to: String(to),
    tz: String(tz),
    conversation_limit: "30",
  });
  assert.equal(await total.innerText(), "100");
  assert.equal(allowanceRequests, 1);

  await ranges.getByRole("button", { name: "7D" }).click();
  await olderStarted.promise;
  await ranges.getByRole("button", { name: "30D" }).click();
  await total.filter({ hasText: "300" }).waitFor();
  olderReport.resolve();
  await olderFinished.promise;
  assert.equal(await selected.innerText(), "30D");
  assert.equal(await total.innerText(), "300");
  assert.equal(allowanceRequests, 1);

  const settings = page.locator(".settings-nav");
  await settings.getByRole("button", { name: "首选项" }).click();
  await total.waitFor({ state: "detached" });
  await settings.getByRole("button", { name: "用量" }).click();
  await total.filter({ hasText: "100" }).waitFor();
  assert.deepEqual(reports.at(-1), reports[0]);
  assert.equal(await selected.innerText(), "今天");
});

test("an official check leaves other accounts usable and its cooldown stays on its own card", async t => {
  const gateway = await startGateway();
  const browser = await openBrowser(gateway);
  const slow = Promise.withResolvers();
  t.after(async () => {
    slow.resolve();
    await browser.close();
    await gateway.stop();
  });
  const page = await browser.newPage();
  const claude = await browser.api("/accounts", { name: "Claude A", provider: "claude_code" });
  const gemini = await browser.api("/accounts", { name: "Gemini B", provider: "gemini" });
  const codex = await browser.api("/accounts", { name: "Codex C", provider: "codex" });
  const accounts = [claude, gemini, codex];
  const calls = [];
  for (const account of accounts) {
    const action = account === codex ? "refresh" : "usage";
    await page.route(`**/api/accounts/${account.id}/${action}`, async route => {
      calls.push(account.name);
      if (account === gemini) await slow.promise;
      await route.fulfill({ json: {
        ...account, status: "signed_in",
        limits: { primary: { used_percent: 28, window_minutes: 300 } },
        usage: account === claude ? { availability: "rate_limited", retry_after_seconds: 420 } : undefined,
      } });
    });
  }
  await page.goto(gateway.base + "/settings/accounts");
  const choose = account => page.locator(".account-choice", { hasText: account.name }).click();
  const check = page.getByRole("button", { name: "查询用量", exact: true });
  await choose(gemini);
  await check.click();
  await page.locator('.account-choice[aria-busy="true"]', { hasText: gemini.name }).waitFor();
  await choose(claude);
  await check.click();
  await page.locator('.account-choice[aria-busy="false"]', { hasText: claude.name }).waitFor();
  await choose(codex);
  await page.getByRole("button", { name: "刷新官方状态" }).click();
  await page.locator(".account-choice.selected .account-mini", { hasText: "72%" }).waitFor();
  slow.resolve();
  await page.locator(".account-choice", { hasText: gemini.name }).locator(".account-mini").waitFor();
  assert.deepEqual(calls, [gemini.name, claude.name, codex.name]);
  assert.match(await page.locator(".account-choice.selected").innerText(), /Codex C/);

  await page.route("**/api/usage/allowance", route => route.fulfill({ json: accounts.map(account => ({
    account_id: account.id, account: account.name, provider: account.provider,
    window: "primary", window_minutes: 300, used_percent: 28, resets_at: null,
    estimated_remaining_tokens: null, used_tokens: 0,
  })) }));
  await page.goto(gateway.base + "/usage");
  const card = account => page.locator(".quota-card", { hasText: account.name });
  await card(claude).locator(".quota-refresh").click();
  await card(claude).locator(".quota-refresh small").waitFor();
  assert.ok(await card(gemini).locator(".quota-refresh").isEnabled());
  assert.ok(await card(codex).locator(".quota-refresh").isEnabled());
});

test("a held agy shares its failure across both pages while other accounts finish", {
  skip: process.platform === "win32",
}, async t => {
  const bin = await mkdtemp(join(tmpdir(), "tendly-test-agy-"));
  const agy = join(bin, "agy");
  t.after(() => rm(bin, { recursive: true, force: true }));
  await writeFile(agy, `#!/usr/bin/env node
const fs = require("node:fs");
const dir = process.env.HOME + "/.gemini/";
if (process.argv[2] !== "usage") process.exit(2);
fs.appendFileSync(dir + "checks", "x");
function respond() {
  if (fs.existsSync(dir + "hold")) return setTimeout(respond, 25);
  if (fs.existsSync(dir + "fail")) {
    console.error("private fixture data");
    process.exit(7);
  }
  const left = fs.existsSync(dir + "updated") ? "61%" : "75%";
  console.log(["Gemini Models", "Five Hour Limit Remaining", left, new Date(Date.now() + 3600000).toISOString()].join("\\t"));
}
respond();
`, { mode: 0o700 });
  const gateway = await startGateway({ env: () => ({
    TENDLY_GEMINI_BIN: agy,
    // The development gateway needs the account entry point, not a directory.
    ...(!process.env.TENDLY_E2E_SERVER && { TENDLY_ACCOUNT_BRIDGE: join(import.meta.dirname, "../../packages/native-bridge/account.mjs") }),
  }) });
  t.after(() => gateway.stop());
  const browser = await openBrowser(gateway);
  t.after(() => browser.close());
  const seed = async name => {
    const account = await browser.api("/accounts", { name, provider: "gemini" });
    const view = await browser.api(`/accounts/${account.id}/usage`, {});
    assert.equal(view.usage?.availability, "available", view.error);
    await writeFile(join(view.storage_path, "updated"), "");
    return view;
  };
  const [slow, fast, other] = await Promise.all(["A held", "B quick", "C quick"].map(seed));
  const hold = join(slow.storage_path, "hold");
  await writeFile(hold, "");
  await writeFile(join(slow.storage_path, "fail"), "");
  const results = () => readFile(join(slow.storage_path, "checks"), "utf8");
  const settings = await browser.newPage(), usage = await browser.newPage();
  await Promise.all([settings.goto(gateway.base + "/settings/accounts"), usage.goto(gateway.base + "/usage")]);
  const card = account => usage.locator(".quota-card", { hasText: account.name });
  const row = account => settings.locator(".account-choice", { hasText: account.name });
  const check = account => card(account).locator(".quota-refresh");
  const clickTwice = button => button.evaluate(node => { node.click(); node.click(); });
  const status = settings.getByRole("button", { name: "刷新官方状态" });
  const query = settings.getByRole("button", { name: "查询用量", exact: true });
  await row(slow).click();
  await clickTwice(status);
  await until(async () => (await results()) === "xx", 5000, "agy starting");
  assert.ok(await query.isDisabled());
  await clickTwice(check(slow));
  await card(slow).locator('[aria-busy="true"]').waitFor();
  assert.ok(await check(slow).isDisabled());
  await row(fast).click();
  await query.click();
  await check(other).click();
  await row(fast).locator(".account-mini", { hasText: "61%" }).waitFor();
  await card(other).locator(".quota-percent", { hasText: "61%" }).waitFor();
  assert.equal(await row(slow).getAttribute("aria-busy"), "true");
  assert.ok(await check(slow).isDisabled());

  await rm(hold);
  await card(slow).locator(".quota-notice", { hasText: "exited with 7" }).waitFor();
  await row(slow).getByText("旧数据").waitFor();
  assert.match(await settings.locator(".account-choice.selected").innerText(), /B quick/);
  await row(slow).click();
  for (const error of [settings.locator(".account-error"), card(slow).locator(".quota-notice")]) {
    assert.match(await error.innerText(), /Gemini.*agy.*exited with 7/);
    assert.doesNotMatch(await error.innerText(), /Claude|private fixture data/);
  }
  assert.ok(await status.isDisabled());
  assert.ok(await check(slow).isDisabled());
  assert.match(await row(slow).innerText(), /75%/);
  assert.match(await card(slow).innerText(), /75%[\s\S]*旧数据/);
  assert.equal(await results(), "xx", "one seed and one failed agy, with no retry");
  const current = await browser.api(`/accounts/${slow.id}`);
  assert.equal(current.quota_refresh.figures_checked_at, slow.quota_refresh.figures_checked_at);
  assert.equal(current.quota_refresh.failures, 1);
  assert.ok(current.quota_refresh.stale);
  assert.deepEqual(browser.errors, []);
});

test("quota timeouts and list failures are visible without replacing old figures", async t => {
  const gateway = await startGateway();
  const browser = await openBrowser(gateway);
  t.after(async () => { await browser.close(); await gateway.stop(); });
  const page = await browser.newPage();
  const account = await browser.api("/accounts", { name: "Personal", provider: "gemini" });
  const failed = {
    ...account, status: "error", usage: { availability: "query_failed", source: "agy_quota" },
    limits: { primary: { used_percent: 28, window_minutes: 300 } },
    quota_refresh: { stale: true, failures: 1, figures_checked_at: new Date().toISOString() },
  };
  await page.route("**/api/accounts", route => route.fulfill({ json: [failed] }));
  await page.route(`**/api/accounts/${account.id}/usage`, route => route.fulfill({ json: {
    ...failed, error: "agy did not answer within 45 seconds; it may not be able to reach Google.",
  } }));
  await page.goto(gateway.base + "/settings/accounts");
  const error = page.locator(".account-error");
  await error.filter({ hasText: "Gemini" }).waitFor();
  assert.doesNotMatch(await error.innerText(), /Claude/);
  await page.getByRole("button", { name: "查询用量", exact: true }).click();
  await error.filter({ hasText: /Gemini.*超时.*45/ }).waitFor();
  await page.route("**/api/usage/allowance", route => route.fulfill({ json: [{
    account_id: account.id, account: account.name, provider: "gemini", window: "primary",
    window_minutes: 300, used_percent: 28, resets_at: null, estimated_remaining_tokens: null, used_tokens: 0,
  }] }));
  await page.goto(gateway.base + "/usage");
  const notice = page.locator(".quota-notice");
  await notice.filter({ hasText: "Gemini" }).waitFor();
  assert.doesNotMatch(await notice.innerText(), /Claude/);
  const fail = route => route.fulfill({ status: 503, json: { error: "fixture offline" } });
  await page.route("**/api/usage/allowance", fail);
  await page.locator(".quota-refresh").click();
  await notice.filter({ hasText: /Gemini.*超时.*45/ }).waitFor();
  await page.getByRole("alert").filter({ hasText: /额度列表读取失败.*fixture offline/ }).waitFor();
  assert.match(await page.locator(".quota-card").innerText(), /72%[\s\S]*旧数据/);
  await page.goto(gateway.base + "/settings/accounts");
  await page.locator(".account-mini", { hasText: "72%" }).waitFor();
  await page.route("**/api/accounts", fail);
  await page.getByRole("button", { name: "刷新账号列表" }).click();
  await page.getByRole("alert").filter({ hasText: /账号列表读取失败.*fixture offline/ }).waitFor();
  assert.match(await page.locator(".account-mini").innerText(), /72%/);
});
