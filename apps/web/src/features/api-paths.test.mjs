import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join, relative } from "node:path";
import { request } from "./api.ts";
import { loadMessageDelivery, loadRecentRefs, withdrawBrainMessage } from "./orchestrator.ts";
import { sessionConnections } from "./session-connection.ts";

let calls;
let previousFetch;
beforeEach(() => {
  calls = [];
  previousFetch = globalThis.fetch;
  globalThis.fetch = async (url, init = {}) => {
    calls.push({ url: String(url), method: init.method ?? "GET" });
    return Response.json(
      String(url).includes("/recent-refs")
        ? { refs: [{ ref: { kind: "ticket", id: "t1" } }] }
        : {
            message: { delivery: "delivered", reason: null },
          },
    );
  };
});
afterEach(() => {
  globalThis.fetch = previousFetch;
});

test("the brain's recently mentioned objects are read once under /api, never /api/api", async () => {
  assert.deepEqual(await loadRecentRefs("brain-1"), ["ticket:t1"]);
  assert.deepEqual(calls, [{ url: "/api/orchestrator/brains/brain-1/recent-refs", method: "GET" }]);
});

test("a queued message's delivery is polled under /api, never /api/api", async () => {
  const message = await loadMessageDelivery("brain-1", "m-1");
  assert.equal(message.delivery, "delivered");
  assert.deepEqual(calls, [
    { url: "/api/orchestrator/brains/brain-1/objects/message%3Am-1?detail=true", method: "GET" },
  ]);
});

test("withdrawing a held message posts once under /api", async () => {
  await withdrawBrainMessage("brain-1", "m-1");
  assert.deepEqual(calls, [{ url: "/api/orchestrator/brains/brain-1/messages/m-1/withdraw", method: "POST" }]);
});

test("request refuses a path that already carries the /api prefix, without sending it", async () => {
  await assert.rejects(request("/api/orchestrator/brains"), /without the \/api prefix/);
  await assert.rejects(request("/api"), /without the \/api prefix/);
  assert.deepEqual(calls, []);
  await request("/orchestrator/brains");
  assert.deepEqual(calls, [{ url: "/api/orchestrator/brains", method: "GET" }]);
});

test("focusing a stopped chat asks for an automatic start; an explicit open does not", async () => {
  const stopped = { id: "s-1", status: "stopped", error: null };
  sessionConnections.requestOpen("s-1", { automatic: true });
  await sessionConnections.ensure(stopped);
  sessionConnections.requestOpen("s-1");
  await sessionConnections.ensure(stopped);
  assert.deepEqual(
    calls.map(call => `${call.method} ${call.url}`),
    ["POST /api/sessions/s-1/start?automatic=true", "POST /api/sessions/s-1/start"],
  );
});

/** Every `.ts`/`.vue` source file under src, tests left out. */
function sources(dir) {
  return readdirSync(dir).flatMap(name => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return sources(path);
    return /\.(ts|vue)$/.test(name) && !/\.test\./.test(name) ? [path] : [];
  });
}

test("no source passes a literal /api/... path to request(), which adds /api itself", () => {
  const root = fileURLToPath(new URL("../", import.meta.url));
  // `request(` or `request<...>(` with any whitespace or line break before the literal.
  const call = /\brequest(?:<(?:[^<>]|<[^<>]*>)*>)?\(\s*[`"']\/api(?:\/|[`"'])/g;
  const found = [];
  for (const file of sources(root)) {
    const text = readFileSync(file, "utf8");
    for (const match of text.matchAll(call)) {
      const line = text.slice(0, match.index).split("\n").length;
      found.push(`${relative(root, file)}:${line}`);
    }
  }
  assert.deepEqual(found, []);
});
