import { test } from "node:test";
import assert from "node:assert/strict";
import {
  attentionLine,
  attentionText,
  ticketAttention,
  ticketRowActions,
  ticketStatus,
  schedulerSettings,
  waitingText,
} from "./orchestrator.ts";
import { ticketBadge } from "./ticket-badge.ts";
import { runChipSaysRunning } from "./ticket-run.ts";
import { ticketExecutor } from "./ticket-executor.ts";
import { ticketsLine } from "./peers.ts";
import { keptText, openHint, remoteKind, remoteNote, remoteText, workspaceChoice } from "./ticket-remote.ts";
import { zhCN } from "../i18n/index.ts";

const fill = (text, values = {}) => text.replace(/\{(\w+)\}/g, (_, key) => values[key] ?? `{${key}}`);
const en = (source, values) => fill(source, values);
const zh = (source, values) => fill(zhCN[source] ?? source, values);
const now = Date.parse("2026-01-01T12:00:00Z");
const remote = changes => ({
  run_id: "r",
  machine_id: "m",
  machine_name: "Studio",
  state: "running",
  status: "running",
  message: "An English sentence of the server",
  reachable: true,
  problem: null,
  updated_at: "2026-01-01T11:55:00Z",
  session_id: "s-there",
  can_open: false,
  messages: { waiting: 0, taken: 0, uncertain: [] },
  ...changes,
});
const ticket = (run, changes) => ({
  id: "t",
  key: "A",
  title: "Work",
  stage: "running",
  provider: "codex",
  endpoint_id: "theirs",
  acceptance: [],
  session_id: "stand-in",
  activity: "working",
  machine: "m",
  machine_name: "Studio",
  remote: run && remote(run),
  ...changes,
});
const all = {
  running: { status: "running" },
  approval: { status: "waiting_for_approval" },
  question: { status: "waiting_for_answer" },
  interrupted: { status: "interrupted", reason: "restarted" },
  undelivered: { status: "delivery_failed" },
  uncertain: { messages: { waiting: 0, taken: 0, uncertain: [{ message_id: "x", error: "timed out" }] } },
  away: { reachable: false, problem: "connection refused" },
  lost: { status: "lost", reachable: false, problem: "paired anew" },
  fetch: { fetch_error: "no space" },
  start_failed: { status: "start_failed" },
  cancelled: { status: "cancelled" },
  finished: { status: "finished" },
  failed: { status: "finished", failure: { message: "quota" } },
  placing: { state: "placing", status: "placing" },
  starting: { state: "starting", status: "starting" },
  closing: { state: "closing", status: "finished" },
  closed: { state: "closed", status: "finished" },
};

test("each state of a run is said in the page's language and names the machine, not in the server's English", () => {
  for (const [kind, run] of Object.entries(all)) {
    assert.equal(remoteKind(remote(run)), kind);
    const said = remoteText(ticket(run), zh, now);
    assert.match(said, /Studio/, kind);
    assert.match(said, /[一-龥]/, kind);
    assert.doesNotMatch(said, /English sentence|\{\w+\}/, kind);
  }
  assert.equal(remoteText(ticket(all.away), zh, now), "联系不上 Studio · 最后更新 5 分钟前");
  assert.equal(remoteText(ticket(all.approval), zh, now), "在 Studio 上等待批准");
});

test("a state this version does not know falls back on the server's sentence, and is no blank", () => {
  assert.equal(remoteText(ticket({ status: "teleported" }), zh, now), "An English sentence of the server");
  assert.match(remoteText(ticket({ status: "teleported", message: "" }), zh, now), /Studio/);
  assert.equal(ticketStatus(ticket({ status: "teleported" })).label, "Unrecognised state");
});

test("what is most wrong is said first, as the server does", () => {
  assert.equal(remoteKind(remote({ ...all.away, ...all.uncertain })), "away");
  assert.equal(remoteKind(remote({ ...all.fetch, ...all.uncertain })), "fetch");
  assert.equal(remoteKind(remote({ ...all.away, status: "lost" })), "lost");
});

test("an interrupted, lost or unconfirmed run waits for the person; one out of reach does not", () => {
  for (const kind of ["interrupted", "lost", "uncertain"]) {
    const item = ticket(all[kind], { activity: "stopped" });
    const need = ticketAttention(item);
    assert.equal(need?.kind, "stuck", kind);
    assert.equal(attentionText(item, need, zh), remoteText(item, zh), kind);
    assert.equal(ticketStatus(item).waiting, true);
  }
  assert.equal(ticketAttention(ticket(all.away)), undefined);
  assert.equal(ticketStatus(ticket(all.away)).label, "Out of reach");
});

test("an approval there is one line that says where, said once", () => {
  const item = ticket(all.approval, { activity: "waiting_for_approval" });
  const need = ticketAttention(item);
  assert.equal(need.kind, "approval");
  assert.deepEqual(attentionLine({ ...need, ticket: item }, zh), {
    state: false,
    failed: "",
    text: "在 Studio 上等待批准",
  });
});

test("nothing is shown as moving on a machine that cannot be asked", () => {
  assert.equal(runChipSaysRunning(ticket(all.running)), true);
  assert.equal(ticketBadge(ticket(all.running)).live, true);
  for (const kind of ["away", "lost"]) {
    assert.equal(runChipSaysRunning(ticket(all[kind])), false);
    assert.equal(ticketBadge(ticket(all[kind])).live, false);
  }
});

test("a row offers nothing this machine cannot do for a worker elsewhere", () => {
  const ids = (run, session = false, changes = {}) => {
    const { primary, menu } = ticketRowActions(ticket(run, changes), { session });
    return [...(primary ? [primary] : []), ...menu];
  };
  for (const run of Object.values(all))
    for (const action of ids(run)) assert.ok(!["swap", "executor", "restart", "interrupt"].includes(action.id));
  assert.ok(ids(all.running, true).some(action => action.label === "Open its session there"));
  assert.ok(!ids(all.running).some(action => action.id === "open"));
  assert.ok(ids(all.running).some(action => action.id === "message"));
  assert.ok(!ids(all.interrupted, false, { activity: "stopped" }).some(action => action.id === "message"));
  assert.ok(!ids(null, false, { stage: "draft", session_id: null }).some(action => action.id === "executor"));
});

test("a queued ticket says which machine it waits for and why", () => {
  const queued = ticket(null, { stage: "queued", session_id: null });
  const said = kind => waitingText({ kind, reason: "Studio: English" }, zh, queued);
  const lines = ["machine", "machine_away", "machine_endpoint", "machine_slots"].map(said);
  for (const line of lines) assert.match(line, /^等 Studio：.*[一-龥]/);
  assert.equal(new Set(lines).size, 4);
  assert.equal(said("something_new"), "Studio: English");
  const blocked =
    "Studio has no workspace with this repository. Add the repository there as a workspace first; it is not cloned for you.";
  const held = { ...queued, blocked };
  assert.match(attentionText(held, ticketAttention(held), zh), /^Studio 上没有包含这个仓库的工作区/);
  assert.equal(ticketStatus(held).label, "Cannot be sent");
});

test("a full machine says how many slots others' tickets take, and nothing when there are none", () => {
  const before = schedulerSettings.value;
  const waiting = { kind: "global_slots", used: 3, limit: 3, reason: "" };
  assert.equal(waitingText(waiting, zh), "等空闲槽位 (3/3)");
  schedulerSettings.value = { ...before, slots_in_use: { total: 3, remote_runs: 2, by_endpoint: {} } };
  assert.equal(waitingText(waiting, zh), "等空闲槽位 (3/3) · 其中 2 个是其他机器派来的");
  schedulerSettings.value = before;
});

test("where it can be opened, what was kept and which workspace was chosen", () => {
  assert.equal(openHint(ticket({ can_open: true }), zh), "");
  assert.match(openHint(ticket(all.running), zh), /完全控制/);
  assert.equal(openHint(ticket(all.lost), zh), "");
  assert.match(openHint(ticket(all.approval), zh), /^请到 Studio 上批准/);
  const kept = { reason: "uncommitted_changes", message: "English", files: ["a", "b", "c", "d"] };
  assert.equal(keptText(ticket({ kept }), zh), "Studio 上保留了工作目录：有未提交的改动 · a, b, c …");
  assert.match(keptText(ticket({ kept: { reason: "new_reason", message: "In words" } }), zh), /In words/);
  assert.equal(workspaceChoice(ticket({ other_workspaces: [] }), zh), "");
  assert.match(workspaceChoice(ticket({ other_workspaces: [{ id: "o", name: "Copy" }] }), zh), /2 个.*Copy/);
});

test("a ticket of this machine is as it was", () => {
  const local = ticket(null, { machine: undefined, machine_name: undefined, endpoint_id: null });
  assert.equal(remoteNote(local, zh), "");
  assert.equal(ticketStatus(local).label, "Running");
  assert.ok(ticketRowActions(local, { session: true }).menu.some(action => action.id === "swap"));
  assert.equal(ticketExecutor(local, [], en).endpoint, "No endpoint chosen");
  assert.equal(ticketExecutor(ticket(all.running), [], zh).endpoint, "Studio 上的端点");
});

test("a paired machine says whether it takes tickets and why not", () => {
  const peer = changes => ({ id: "m", name: "Studio", online: true, ...changes });
  assert.deepEqual(ticketsLine(peer({ tickets_problem: null }), zh), { ok: true, text: "可以接工单" });
  assert.match(ticketsLine(peer({ online: false }), zh).text, /联系不上/);
  assert.equal(ticketsLine(peer({ online: null }), zh), undefined);
  const said = why => ticketsLine(peer({ tickets_problem: why }), zh).text;
  assert.match(
    said("Its version of Tendly (0.1.170) does not run tickets for another machine. Update Tendly there."),
    /0\.1\.170.*版本过旧/,
  );
  assert.match(
    said("It lets this machine only look. In its Settings → Machines, let this machine start sessions too."),
    /只允许查看/,
  );
});
