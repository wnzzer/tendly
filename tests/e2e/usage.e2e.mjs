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
