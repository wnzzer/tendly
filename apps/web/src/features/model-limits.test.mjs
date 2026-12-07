import { test } from "node:test";
import assert from "node:assert/strict";
import {
  environmentLimit,
  nextLimits,
  smallestWindow,
  validWindow,
  windowSourceLabel,
  windowValue,
} from "./model-limits.ts";

test("a typed window reads with separators, and must be a sane size", () => {
  assert.equal(windowValue("200,000"), 200000);
  assert.equal(windowValue(" "), undefined);
  assert.ok(validWindow("") && validWindow("32_768"));
  assert.ok(!validWindow("999") && !validWindow("1.5e3x") && !validWindow("200000000"));
});

test("drafts change only the models they name, and nothing changed saves nothing", () => {
  const saved = { a: 32000, b: 64000 };
  assert.equal(nextLimits(saved, {}), undefined);
  assert.equal(nextLimits(saved, { a: "32,000" }), undefined, "the same value is no change");
  assert.deepEqual(
    nextLimits(saved, { a: "", c: "128000" }),
    { b: 64000, c: 128000 },
    "empty clears one; a new one is added",
  );
});

test("the window in force is the smallest known, with where it came from", () => {
  assert.deepEqual(
    smallestWindow([
      { tokens: 180_000, source: "endpoint" },
      { tokens: 150_000, source: "host_settings" },
      { tokens: 200_000, source: "published" },
    ]),
    { tokens: 150_000, source: "host_settings" },
  );
  assert.equal(
    smallestWindow([
      { tokens: undefined, source: "endpoint" },
      { tokens: 0, source: "environment" },
    ]),
    undefined,
  );
  assert.equal(windowSourceLabel("environment"), "environment variable");
  assert.equal(windowSourceLabel("yours"), "model setting");
});

test("an environment limit is a plain number in one of Claude Code's limit variables", () => {
  const row = (name, value, kind = "literal") => ({ id: name, name, kind, value });
  assert.equal(environmentLimit([row("CLAUDE_CODE_AUTO_COMPACT_WINDOW", "400000")]), 400_000);
  assert.equal(
    environmentLimit([
      row("CLAUDE_CODE_AUTO_COMPACT_WINDOW", "400000"),
      row("CLAUDE_CODE_MAX_CONTEXT_TOKENS", "300000"),
    ]),
    300_000,
  );
  assert.equal(environmentLimit([row("CLAUDE_CODE_MAX_CONTEXT_TOKENS", "", "main_model_context")]), undefined);
  assert.equal(environmentLimit([row("CLAUDE_CODE_AUTO_COMPACT_WINDOW", "400k")]), undefined);
  assert.equal(environmentLimit([row("OTHER", "1")]), undefined);
});
