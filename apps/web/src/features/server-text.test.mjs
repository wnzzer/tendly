import test from "node:test";
import assert from "node:assert/strict";
import { isLongText, serverText } from "./server-text.ts";
import { attentionText, ticketNote } from "./orchestrator.ts";
import { zhCN } from "../i18n/index.ts";

const zh = key => zhCN[key] ?? key;
const en = key => key;

test("a fixed sentence is translated, alone or after the server's own words", () => {
  assert.equal(
    serverText("The model catalog rejected its credentials or account", zh),
    "模型目录拒绝了此端点的凭证或账号",
  );
  assert.equal(
    serverText("备用端点 进程已退出：The worker session is no longer running.", zh),
    "备用端点 进程已退出：Worker 会话已不在运行。",
  );
});

test("an unknown error is shown as written", () => {
  const source = "备用端点 回合失败：request failed: HTTP 502 Bad Gateway";
  assert.equal(serverText(source, zh), source);
  assert.equal(serverText(source, en), source);
  const trace = "request failed\n\n  at connect (net.js:1)\nrequest failed";
  assert.equal(serverText(trace, zh), trace, "lines, blanks and indentation are kept");
  assert.equal(serverText(`${trace}\nIt is disabled`, zh), `${trace}\n已停用`);
});

test("Chinese, names and paths are left alone", () => {
  for (const text of ["备用端点 额度用尽，2h 后重置", "备用端点", "gpt-5.3-codex", "/srv/demo/app"])
    assert.equal(serverText(text, zh), text);
  assert.equal(serverText(null, zh), "");
});

test("only long reasons fold", () => {
  assert.ok(!isLongText("request failed: HTTP 502 Bad Gateway"));
  assert.ok(isLongText("x".repeat(321)));
  assert.ok(isLongText("a\nb\nc\nd\ne\nf"));
});

test("only the server's words are translated: a worker's own report stays as written", () => {
  const ticket = { stage: "running", session_id: "s", activity: "idle", acceptance: [] };
  const words = "It is disabled";
  const blocked = { ...ticket, last_report: { state: "blocked", summary: words } };
  assert.equal(attentionText(blocked, { kind: "stuck", text: words }, zh), words);
  const stalled = { ...ticket, stall: { kind: "failed", reason: words } };
  assert.equal(attentionText(stalled, { kind: "stuck", text: words }, zh), "已停用");
  assert.equal(ticketNote({ ...ticket, stage: "queued", start_error: words }, zh), "已停用");
});
