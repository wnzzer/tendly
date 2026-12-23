import test from "node:test";
import assert from "node:assert/strict";
import { serverText, serverTip, UNKNOWN_ERROR } from "./server-text.ts";
import { attentionText, ticketNote } from "./orchestrator.ts";
import { zhCN } from "../i18n/index.ts";

const zh = key => zhCN[key] ?? key;
const en = key => key;

test("a fixed sentence is translated, alone or after the server's own words", () => {
  assert.deepEqual(serverText("The model catalog rejected its credentials or account", zh), {
    text: "模型目录拒绝了此端点的凭证或账号",
  });
  assert.deepEqual(serverText("备用端点 进程已退出：The worker session is no longer running.", zh), {
    text: "备用端点 进程已退出：Worker 会话已不在运行。",
  });
});

test("the reasons a ticket is not restarted are said in the page's language", () => {
  assert.deepEqual(
    serverText(
      "Endpoint Spare cannot be used: The model catalog rejected its credentials or account. Choose another endpoint, or fix it in Settings → Endpoint profiles.",
      zh,
    ),
    { text: "端点 Spare 不可用：模型目录拒绝了此端点的凭证或账号。请换一个端点，或到「设置 → 端点配置」里修复。" },
  );
  for (const reason of [
    "The ticket is waiting for acceptance; only the person sends it back to a stopped worker.",
    "The ticket's worker is still running; send it a message instead of restarting it.",
    "The ticket is not started yet or is queued; there is no worker to restart.",
    "The ticket is already delivered or cancelled; its worker is not restarted.",
    "The ticket changed while restarting",
    "That ticket is being restarted already",
  ])
    assert.match(serverText(reason, zh).text, /工单/);
});

test("an unknown English error becomes a summary that keeps the original", () => {
  const source = "备用端点 回合失败：request failed: HTTP 502 Bad Gateway";
  assert.deepEqual(serverText(source, zh), { text: `备用端点 回合失败：${zh(UNKNOWN_ERROR)}`, original: source });
  assert.ok(serverTip(source, zh).endsWith(source));
  assert.deepEqual(serverText(source, en), { text: source }, "an English page shows it as it is");
});

test("Chinese, names and paths are left alone", () => {
  for (const text of ["备用端点 额度用尽，2h 后重置", "备用端点", "gpt-5.3-codex", "/srv/demo/app"])
    assert.deepEqual(serverText(text, zh), { text });
  assert.deepEqual(serverText(null, zh), { text: "" });
});

test("only the server's words are translated: a worker's own report stays as written", () => {
  const ticket = { stage: "running", session_id: "s", activity: "idle", acceptance: [] };
  const words = "Could not finish the build step";
  const blocked = { ...ticket, last_report: { state: "blocked", summary: words } };
  assert.equal(attentionText(blocked, { kind: "stuck", text: words }, zh), words);
  const stalled = { ...ticket, stall: { kind: "failed", reason: words } };
  assert.equal(attentionText(stalled, { kind: "stuck", text: words }, zh), zh(UNKNOWN_ERROR));
  assert.equal(ticketNote({ ...ticket, stage: "queued", start_error: "It is disabled" }, zh), "已停用");
});
