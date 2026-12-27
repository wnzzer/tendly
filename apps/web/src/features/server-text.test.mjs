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

test("the reasons a ticket is not restarted are said in the page's language", () => {
  assert.equal(
    serverText(
      "Endpoint Spare cannot be used: The model catalog rejected its credentials or account. Choose another endpoint, or fix it in Settings → Endpoint profiles.",
      zh,
    ),
    "端点 Spare 不可用：模型目录拒绝了此端点的凭证或账号。请换一个端点，或到「设置 → 端点配置」里修复。",
  );
  for (const reason of [
    "The ticket is waiting for acceptance; only the person sends it back to a stopped worker.",
    "The ticket's worker is still running; send it a message instead of restarting it.",
    "The ticket is not started yet or is queued; there is no worker to restart.",
    "The ticket is already delivered or cancelled; its worker is not restarted.",
    "The ticket changed while restarting",
    "That ticket is being restarted already",
    "This ticket's worker is on another machine, and this version cannot restart it from here. Look at it on that machine, or cancel the ticket.",
    "This ticket's worker runs on another machine. This session only stands in for it here and cannot be started; open the worker on that machine.",
    "This session stands in for a worker on another machine, which has not finished and cleaned up yet.",
    "The result of a ticket on another machine goes to this worktree, and that machine has not finished and cleaned up yet. Cancel the ticket, wait until it is over there, or unpair that machine; then this can be cleaned up.",
    "The result of a ticket on another machine goes to this branch, and that machine has not finished and cleaned up yet. Cancel the ticket, wait until it is over there, or unpair that machine; then this can be cleaned up.",
    "The worktree the other machine's work was brought to is gone, so the work cannot be checked here.",
    "The ticket's branch has newer commits from the other machine, and their report was not taken yet. Wait for that report; if the ticket's worktree here is on another branch, switch it back.",
    "The machine this ticket names is no longer paired with this one. Change the ticket's machine.",
  ])
    assert.match(serverText(reason, zh), /工单/);
});

test("a sentence with a machine's name inside is said in the page's language, and names it", () => {
  const kept = what =>
    `This ${what} belongs to a ticket from my-mac.local, which has not taken the result yet. Cancel the ticket there, or unpair that machine in Settings → Machines; then this can be cleaned up.`;
  assert.equal(
    serverText(kept("branch"), zh),
    "这个分支属于 my-mac.local 派来的工单，对方还没取回结果。请在那边取消工单，或在「设置 → 机器」解除与它的配对，之后就可以清理。",
  );
  assert.match(serverText(kept("worktree"), zh), /^这个工作树属于 my-mac\.local /);
  assert.equal(serverText(kept("branch"), en), kept("branch"));
});

test("why a ticket elsewhere does not go on is said in the page's language", () => {
  for (const reason of [
    "How the run stands changes just now. Look at the ticket again.",
    "The ticket has no worker on another machine now, so there is nothing to go on with.",
    "The worker was not interrupted. Send it a message, or restart the ticket.",
    "Contact with Studio is lost, so the run there cannot be gone on with. Restart the ticket, or cancel it.",
    "Studio: It is disabled Put that right first, or restart the ticket elsewhere.",
    "The ticket's run on Studio is not going on now.",
    "The worker's session was deleted on Studio, so there is nothing to go on with. Restart the ticket, or cancel it.",
  ]) {
    const said = serverText(reason, zh);
    assert.match(said, /[一-龥]/, reason);
    assert.doesNotMatch(said, /\{\w+\}|ticket|[Ww]orker's/, reason);
    if (reason.includes("Studio")) assert.match(said, /Studio/);
  }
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
