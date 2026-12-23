import test from "node:test";
import assert from "node:assert/strict";
import { toolHint, toolName, toolTip, TOOL_LABELS } from "./tool-labels.ts";
import { toolRunNames } from "./tool-runs.ts";
import { zhCN } from "../i18n/index.ts";

const zh = key => zhCN[key] ?? key;
const en = key => key;

test("Tendly's own tools keep their names, however the client spells them", () => {
  for (const name of [
    "mcp__tendly__tendly_ticket",
    "tendly / tendly_ticket",
    "mcp_tendly_tendly_ticket",
    "tendly_ticket",
  ])
    assert.equal(toolName(name), "tendly_ticket", name);
});

test("another server's tool keeps its server, and a client's own name is left alone", () => {
  assert.equal(toolName("mcp__docs__search_pages"), "docs / search_pages");
  assert.equal(toolName("docs / search_pages"), "docs / search_pages");
  assert.equal(toolName("mcp__docs__tendly_ticket"), "docs / tendly_ticket");
  assert.equal(toolName("mcp__figma__figma_export"), "figma_export");
  for (const name of ["Bash", "Read", "Edit", "Plan", "Command", "File changes"]) assert.equal(toolName(name), name);
});

test("the words for a call are only in its hint, and claim no single action", () => {
  assert.equal(toolHint("mcp__tendly__tendly_ticket", zh), "规划、查看或修改工单");
  assert.equal(toolTip("mcp__tendly__tendly_ticket", zh), "规划、查看或修改工单\nmcp__tendly__tendly_ticket");
  assert.equal(toolHint("Command", zh), "命令");
  assert.equal(toolHint("Command", en), "");
  assert.equal(toolHint("mcp__tendly__tendly_brand_new", zh), "");
  assert.equal(toolTip("mcp__docs__search_pages", zh), "mcp__docs__search_pages");
});

test("every phrase has a translation, and a run counts calls under the shown name", () => {
  for (const label of TOOL_LABELS) assert.ok(Object.hasOwn(zhCN, label), label);
  const tool = (id, name) => ({ type: "tool", id, name, status: "completed", text: "" });
  const run = {
    type: "tool_run",
    id: "1",
    tools: [tool("1", "mcp__tendly__tendly_ticket"), tool("2", "tendly_ticket"), tool("3", "mcp__docs__search_pages")],
  };
  assert.equal(toolRunNames(run, toolName), "tendly_ticket ×2 · docs / search_pages");
});
