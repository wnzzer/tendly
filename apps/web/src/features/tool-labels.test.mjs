import test from "node:test";
import assert from "node:assert/strict";
import { toolInWords, toolName, TOOL_LABELS } from "./tool-labels.ts";
import { toolRunNames } from "./tool-runs.ts";
import { zhCN } from "../i18n/index.ts";

const zh = key => zhCN[key] ?? key;

test("Tendly's own tools say what they do, however the client spells them", () => {
  for (const name of [
    "mcp__tendly__tendly_ticket",
    "tendly / tendly_ticket",
    "mcp_tendly_tendly_ticket",
    "tendly_ticket",
  ])
    assert.equal(toolName(name, zh), "更新工单", name);
  assert.equal(toolName("mcp__tendly__tendly_status", zh), "查看状态");
  assert.equal(toolName("mcp__tendly__tendly_brand_new", zh), "tendly_brand_new");
  assert.ok(toolInWords("tendly_status"));
});

test("another server's tool leads with the tool, and a client's own name is left alone", () => {
  assert.equal(toolName("mcp__docs__search_pages", zh), "search_pages · docs");
  assert.equal(toolName("docs / search_pages", zh), "search_pages · docs");
  assert.equal(toolName("mcp__docs__tendly_ticket", zh), "tendly_ticket · docs");
  for (const name of ["Bash", "Read", "Edit", "Plan"]) {
    assert.equal(toolName(name, zh), name);
    assert.ok(!toolInWords(name));
  }
  assert.equal(toolName("Command", zh), "命令");
});

test("every label has a translation, and a run counts calls under the shown name", () => {
  for (const label of TOOL_LABELS) assert.ok(Object.hasOwn(zhCN, label), label);
  const tool = (id, name) => ({ type: "tool", id, name, status: "completed", text: "" });
  const run = {
    type: "tool_run",
    id: "1",
    tools: [tool("1", "mcp__tendly__tendly_ticket"), tool("2", "tendly_ticket"), tool("3", "Bash")],
  };
  assert.equal(
    toolRunNames(run, name => toolName(name, zh)),
    "更新工单 ×2 · Bash",
  );
  assert.equal(toolName("mcp__docs__search_pages", zh, true), "search_pages");
});
