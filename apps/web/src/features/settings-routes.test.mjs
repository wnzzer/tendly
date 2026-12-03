import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const routerSource = readFileSync(fileURLToPath(new URL("../router.ts", import.meta.url)), "utf8");

test("Usage and System are sections inside Settings and legacy routes redirect to them", () => {
  assert.match(routerSource, /SETTINGS_SECTIONS\s*=\s*\[[\s\S]*"usage"[\s\S]*"system"[\s\S]*\]/);
  assert.match(
    routerSource,
    /path:\s*"\/system",\s*name:\s*"system",\s*redirect:\s*\{\s*name:\s*"settings",\s*params:\s*\{\s*section:\s*"system"\s*\}\s*\}/,
  );
  assert.match(
    routerSource,
    /path:\s*"\/usage",\s*name:\s*"usage",\s*redirect:\s*\{\s*name:\s*"settings",\s*params:\s*\{\s*section:\s*"usage"\s*\}\s*\}/,
  );
});
