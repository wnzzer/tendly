import assert from "node:assert/strict";
import { test } from "node:test";
import { openBrowser, startGateway } from "./harness.mjs";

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
