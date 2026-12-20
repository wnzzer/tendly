import { test } from "node:test";
import assert from "node:assert/strict";
import { compactTokens, contextMeter, measuredUsage, unreportedContext } from "./context-meter.ts";

test("a share of context needs a window the client actually reported", () => {
  // No window means no denominator, so no percentage is invented from a
  // guessed model size.
  for (const usage of [
    undefined,
    {},
    { context_tokens: 1000 },
    { context_window: 200000 },
    { context_tokens: 1000, context_window: 0 },
    { context_tokens: 1000, context_window: -5 },
    { context_tokens: -1, context_window: 200000 },
    { context_tokens: Number.NaN, context_window: 200000 },
    { context_tokens: 1000, context_window: Number.POSITIVE_INFINITY },
  ]) {
    assert.equal(contextMeter(usage), undefined, JSON.stringify(usage));
  }
  assert.deepEqual(contextMeter({ context_tokens: 50000, context_window: 200000 }), {
    fraction: 0.25,
    percent: 25,
    used: 50000,
    window: 200000,
    level: "normal",
  });
});

test("the meter stays truthful at the edges instead of rounding a real usage away", () => {
  // Real but tiny usage must not display as an empty 0%.
  const tiny = contextMeter({ context_tokens: 12, context_window: 200000 });
  assert.equal(tiny.percent, 1);
  assert.ok(tiny.fraction > 0 && tiny.fraction < 0.001);
  // Genuinely zero stays zero.
  assert.equal(contextMeter({ context_tokens: 0, context_window: 200000 }).percent, 0);
  // A client may report more than its own stated window; the ring cannot
  // overdraw, but the underlying counts stay exact.
  const over = contextMeter({ context_tokens: 260000, context_window: 200000 });
  assert.equal(over.fraction, 1);
  assert.equal(over.percent, 100);
  assert.equal(over.used, 260000);
  assert.equal(over.level, "full");
  assert.equal(contextMeter({ context_tokens: 160000, context_window: 200000 }).level, "high");
  assert.equal(contextMeter({ context_tokens: 159000, context_window: 200000 }).level, "normal");
});

test("compact token labels stay readable without misstating magnitude", () => {
  assert.equal(compactTokens(0), "0");
  assert.equal(compactTokens(999), "999");
  assert.equal(compactTokens(1400), "1.4k");
  assert.equal(compactTokens(12000), "12k");
  assert.equal(compactTokens(200000), "200k");
  assert.equal(compactTokens(1_000_000), "1M");
  assert.equal(compactTokens(1_500_000), "1.5M");
  assert.equal(compactTokens(-1), "0");
  assert.equal(compactTokens(Number.NaN), "0");
});

test("a window the user set wins over the client and the published one", () => {
  const usage = { context_tokens: 10, context_window: 200_000 };
  assert.equal(measuredUsage(usage, { context_window: 1_000_000, source: "yours" }).context_window, 1_000_000);
  assert.equal(
    measuredUsage(usage, { context_window: null, source: "yours" }).context_window,
    undefined,
    "a cleared setting means no window, not the client's",
  );
});

test("otherwise the client's window stands, and the published one fills in for it", () => {
  assert.equal(
    measuredUsage({ context_tokens: 10, context_window: 200_000 }, { context_window: 400_000, source: "published" })
      .context_window,
    200_000,
  );
  assert.equal(
    measuredUsage({ context_tokens: 10 }, { context_window: 400_000, source: "published" }).context_window,
    400_000,
  );
  assert.equal(measuredUsage({ context_tokens: 10 }, undefined).context_window, undefined);
});

test("a window the client assumed rather than read is marked as its own estimate", () => {
  // Claude Code gives a model it does not recognise its own 1M default; the
  // model is published at 922k, so the client's figure is an estimate, not a
  // window the endpoint ever stated.
  const assumed = measuredUsage(
    { context_tokens: 88_635, context_window: 1_000_000 },
    { context_window: 922_000, source: "published", published: 922_000 },
  );
  assert.equal(assumed.context_window, 1_000_000, "the client's figure is what it is running against");
  assert.equal(assumed.context_window_estimated, true);
  // Agreement is no estimate, and neither is a window the user set.
  assert.equal(
    measuredUsage(
      { context_tokens: 10, context_window: 200_000 },
      { context_window: 200_000, source: "published", published: 200_000 },
    ).context_window_estimated,
    undefined,
  );
  assert.equal(
    measuredUsage(
      { context_tokens: 10, context_window: 1_000_000 },
      { context_window: 800_000, source: "yours", published: 922_000 },
    ).context_window_estimated,
    undefined,
  );
  // Nothing published to weigh it against: the figure stands unmarked.
  assert.equal(
    measuredUsage({ context_tokens: 10, context_window: 200_000 }, { context_window: 200_000, source: "published" })
      .context_window_estimated,
    undefined,
  );
  // Only a window the client reported can be its estimate.
  assert.equal(
    measuredUsage({ context_tokens: 10 }, { context_window: 922_000, source: "published", published: 922_000 })
      .context_window_estimated,
    undefined,
  );
});

test("with no usage there is nothing to measure", () => {
  assert.equal(measuredUsage(undefined, { context_window: 1, source: "yours" }), undefined);
});

test("a window with no reading of what fills it is said to be unreported, never 0%", () => {
  // What a gateway that counts only at the end of the stream leaves behind: the
  // window the client assumed, and no prompt it could see.
  assert.equal(unreportedContext({ context_window: 1_000_000 }), true);
  assert.equal(unreportedContext({ context_window: 1_000_000, input_tokens: 0 }), true);
  // A real reading, or nothing said at all, is not this case.
  assert.equal(unreportedContext({ context_tokens: 88_635, context_window: 1_000_000 }), false);
  assert.equal(unreportedContext({ context_tokens: 0, context_window: 1_000_000 }), false);
  assert.equal(unreportedContext({ context_tokens: 4000 }), false);
  assert.equal(unreportedContext({}), false);
  assert.equal(unreportedContext(undefined), false);
});

test("a window set by the environment or the host's settings is the one measured against, and says so", () => {
  // Claude Code reports 1M; the host's settings.json compacts at 400k.
  const usage = { context_tokens: 100_000, context_window: 1_000_000 };
  const host = measuredUsage(usage, { context_window: 400_000, source: "host_settings", published: 1_000_000 });
  assert.equal(host.context_window, 400_000);
  assert.equal(host.context_window_source, "host_settings");
  assert.equal(host.context_window_estimated, undefined);
  const env = measuredUsage(usage, { context_window: 150_000, source: "environment", published: 200_000 });
  assert.equal(env.context_window, 150_000);
  assert.equal(env.context_window_source, "environment");
  assert.equal(measuredUsage(usage, { context_window: 180_000, source: "endpoint" }).context_window_source, "endpoint");
  // Nothing set: the client's own figure stands, with no source claimed for it.
  const own = measuredUsage(
    { context_tokens: 10, context_window: 200_000 },
    { context_window: 200_000, source: "published" },
  );
  assert.equal(own.context_window_source, undefined);
  // The published one filling in for a client that said nothing is marked as such.
  assert.equal(
    measuredUsage({ context_tokens: 10 }, { context_window: 200_000, source: "published" }).context_window_source,
    "published",
  );
});

test("the live client budget is distinct from the launch setting", () => {
  const known = { context_window: 80_000, source: "endpoint", published: 120_000 };
  const usage = { context_tokens: 38_000, context_window: 76_000 };
  for (const provider of ["codex", "pi"]) {
    const measured = measuredUsage(usage, known, provider);
    assert.equal(contextMeter(measured).percent, 50);
    assert.equal(measured.context_window_source, "client");
    assert.equal(measured.context_window_estimated, undefined);
  }
  assert.equal(measuredUsage({ context_tokens: 100 }, known, "codex").context_window, 80_000);
  assert.equal(measuredUsage({ context_tokens: 100 }, known, "gemini").context_window, undefined);
});
