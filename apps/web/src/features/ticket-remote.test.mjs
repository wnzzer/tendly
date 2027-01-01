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
import {
  codeRefused,
  codeRefusedText,
  keptText,
  leftThere,
  openHint,
  remoteChoices,
  remoteKind,
  remoteNote,
  remoteText,
  workspaceChoice,
} from "./ticket-remote.ts";
import { machineProblem } from "./machine-problem.ts";
import { configuring, goingOn, restarting } from "./action-outcomes.ts";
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
  continuing: { status: "interrupted", continuing: true },
  away: { reachable: false, problem: "connection refused" },
  refused: { reachable: false, problem: "It lets this machine only look.", refused: "not_allowed" },
  lost: { status: "lost", reachable: false, problem: "paired anew" },
  fetch: { fetch_error: "no space" },
  start_failed: { status: "start_failed" },
  cancelled: { status: "cancelled" },
  finished: { status: "finished" },
  failed: { status: "finished", failure: { message: "quota" } },
  blocked: { state: "placing", status: "blocked", reachable: false },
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
  for (const kind of ["interrupted", "lost", "refused", "uncertain"]) {
    const item = ticket(all[kind], { activity: "stopped" });
    const need = ticketAttention(item);
    assert.equal(need?.kind, "stuck", kind);
    assert.equal(attentionText(item, need, zh), remoteText(item, zh), kind);
    assert.equal(ticketStatus(item).waiting, true);
  }
  assert.equal(ticketAttention(ticket(all.away)), undefined);
  // Told to go on it is not theirs any more, though what held it up is still written down.
  const stall = { kind: "exited", reason: "Interrupted", session_id: "s", since: "" };
  assert.equal(ticketAttention(ticket(all.continuing, { stall })), undefined);
  assert.equal(ticketStatus(ticket(all.away)).label, "Out of reach");
});

test("code that was not taken says why, with the files it is about", () => {
  const CASE =
    'Some names differ only in case or Unicode normalization, so macOS would keep only one file of each and the worktree would always show changes. Rename them: "Case.txt" and "case.txt", "a \\"b\\"" and "A \\"b\\"" and 3 more';
  const item = ticket({ status: "finished", code_refused: CASE });
  assert.equal(codeRefusedText(item, zh), "代码没能取回：文件名只有大小写不同");
  assert.equal(codeRefusedText(item, en), "The code was not taken: file names that differ only in case");
  const { files, more } = codeRefused(item, zh);
  assert.deepEqual(files, ["Case.txt ↔ case.txt", 'a "b" ↔ A "b"']);
  assert.equal(more, 3);
  const two = CASE.replace(/"Case[^]*$/, '"\\u{e9}" and "e\\u{301}" (the same name in two Unicode normalizations)');
  assert.equal(codeRefusedText(ticket({ code_refused: two }), zh), "代码没能取回：文件名只有 Unicode 写法不同");
  assert.deepEqual(codeRefused(ticket({ code_refused: two }), zh).files, ["é ↔ e\u0301"]);
  for (const [said, why] of [
    ['Submodules are not supported when a ticket runs on another machine: "lib"', "包含子模块"],
    ["Commit 12 does not build on 34, the commit the work started from", "没有接在之前的提交后面"],
    ["HEAD is at 12 there, without the commits of 34 that were reported before", "没有接在之前的提交后面"],
    ["The code bundle is 80.0 MiB (83886080 bytes); the limit is 64.0 MiB", "超过大小上限"],
    ["The code bundle is at least 80.0 MiB (83886080 bytes); the limit is 64.0 MiB", "超过大小上限"],
  ])
    assert.equal(codeRefusedText(ticket({ code_refused: said }), zh), `代码没能取回：${why}`);
  // Of words not known here only the kind is said, and they are kept to unfold.
  const odd = ticket({ code_refused: "Something else" });
  assert.equal(codeRefusedText(odd, zh), "代码没能取回");
  assert.equal(codeRefused(odd, zh).original, "Something else");
  assert.equal(codeRefusedText(ticket({}), zh), "");
  assert.equal(codeRefusedText({ ...item, stage: "delivered" }, zh), "");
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

test("what can be decided follows how it stands, and an interruption comes before a lost message", () => {
  const lost = [{ message_id: "x", text: "Use tabs" }];
  const choices = (run, changes) => remoteChoices(ticket(run, changes));
  const none = { goOn: false, resend: [], restart: true, cancel: false };
  assert.deepEqual(choices({ ...all.interrupted, can_continue: true }), { ...none, goOn: true });
  // Its session was deleted there.
  assert.deepEqual(choices(all.interrupted), none);
  const both = { ...all.interrupted, can_continue: true, messages: { waiting: 0, taken: 0, uncertain: lost } };
  assert.equal(remoteKind(remote(both)), "interrupted");
  assert.deepEqual(choices(both), { ...none, goOn: true, resend: lost });
  assert.deepEqual(choices({ ...both, status: "running" }), { ...none, resend: lost });
  assert.deepEqual(choices(all.lost), { ...none, cancel: true });
  assert.deepEqual(choices(all.refused), { ...none, cancel: true });
  assert.equal(choices(all.away), undefined);
  assert.deepEqual(choices({ ...all.away, long_away: true }), { ...none, cancel: true });
  assert.equal(choices(all.running), undefined);
  assert.equal(choices({ ...all.interrupted, continuing: true }), undefined);
  // Held up for another reason, such as its endpoint's quota.
  const stall = { kind: "quota", reason: "Used up", session_id: "s", since: "" };
  assert.deepEqual(choices({ status: "finished" }, { stall }), none);
  // Sent out anew and waiting for its machine: it may still go elsewhere. A plan is changed as a plan.
  const queued = { stage: "queued", waiting_for: { kind: "machine_away", reason: "" } };
  assert.deepEqual(choices(null, queued), { ...none, cancel: true });
  assert.equal(choices(null, { ...queued, session_id: null }), undefined);
  assert.equal(choices(all.interrupted, { machine: undefined }), undefined);
  assert.equal(ticketRowActions(ticket(all.interrupted), { session: false }).primary.id, "decide");
});

test("handed over, the same can be decided, but it is not taken from a worker at work", () => {
  const lost = [{ message_id: "x", text: "Use tabs" }];
  const review = (run, changes) => ticket(run, { stage: "review", activity: "idle", ...changes });
  const choices = run => remoteChoices(review(run));
  const none = { goOn: false, resend: [], restart: true, cancel: false };
  assert.deepEqual(choices(all.lost), { ...none, cancel: true });
  assert.deepEqual(choices(all.refused), { ...none, cancel: true });
  assert.equal(choices(all.away), undefined);
  assert.deepEqual(choices({ ...all.away, long_away: true }), { ...none, cancel: true });
  assert.deepEqual(choices({ ...all.interrupted, can_continue: true }), { ...none, goOn: true });
  assert.equal(choices(all.continuing), undefined);
  // A message may be lost while its worker is at work, and after that.
  const messages = { waiting: 0, taken: 0, uncertain: lost };
  for (const status of ["starting", "running", "waiting_for_approval"])
    assert.deepEqual(choices({ status, messages }), { ...none, restart: false, resend: lost }, status);
  assert.deepEqual(choices({ status: "finished", messages }), { ...none, resend: lost });
  // No stall is written down for a rework that ended badly.
  for (const kind of ["failed", "cancelled", "start_failed", "undelivered"])
    assert.deepEqual(choices(all[kind]), none, kind);
  // That one is sent again by itself.
  assert.equal(choices({ ...all.undelivered, messages: { ...messages, waiting: 1, uncertain: [] } }), undefined);
  for (const kind of ["running", "approval", "question", "finished", "fetch", "closed"])
    assert.equal(choices(all[kind]), undefined, kind);
  // It can still be accepted from its row.
  const actions = ticketRowActions(review(all.lost), { session: false });
  assert.ok([actions.primary, ...actions.menu].some(action => action?.id === "decide"));
  assert.equal(ticketAttention(review(all.lost)).kind, "ready");
});

test("sending it out anew says first what stays there", () => {
  const said = run => leftThere(ticket({ run_id: "r1", base: "b".repeat(40), ...run }), zh).join("\n");
  assert.match(said({}), /没有取回过提交/);
  assert.doesNotMatch(said({ head_there: "b".repeat(40) }), /还没取回的提交/);
  const more = said({ head: "c".repeat(40), head_there: "d".repeat(40), uncommitted: 2 });
  for (const part of [/提交 cccccccccc 继续/, /没取回的提交（到 dddddddddd）/, /2 个文件没有提交/, /tendly\/late-r1/])
    assert.match(more, part);
  assert.match(said(all.away), /现在联系不上 Studio，可能还有别的内容/);
  assert.match(said(all.lost), /留在那边/);
  assert.match(said(all.uncertain), /不会转给新的 worker/);
});

/** What crates/server/src/peer_route.rs says of an address that did not do, each to be told apart here. */
const REFUSED = [
  "studio cannot be reached: what answers at its address does not hold this pairing, so no key was sent. The pairing was removed or made anew there, or another machine has this address now. If the address is right, remove it here and pair again.",
  "studio cannot be reached: what answers at its address refused the connection (403), so no key was sent. Tendly there may not be set to answer for this address (TENDLY_ALLOWED_ORIGINS), or a proxy in front of it refuses.",
  "studio cannot be reached: what answers at its address takes no secure channel (404), so no key was sent. It is an older Tendly, or something else. Update Tendly there, and check the address.",
  "studio cannot be reached: something answered at its address, but not as Tendly does, so no key was sent. Check the address, and what uses that port there.",
  "studio cannot be reached: something at its address answered 502, so Tendly is likely not running behind it. Start Tendly there.",
  "studio could not be verified: what answers at its address hung up before it proved to be the paired machine, so no key was sent. Either the connection was cut, or the pairing was removed there. Try again first. If it stays so, look on that machine, in Settings → Machines, whether this one is listed. Only if it is not, remove it here and pair again.",
  "studio cannot be reached: the connection broke while the two machines were checking each other, so no key was sent. Try again. If it stays so, check the network between them, and that Tendly keeps running there.",
  "studio cannot be reached: the time for trying this machine's addresses ran out before this one answered. Try again. If it stays so, check the network between the two machines, and that Tendly is running there.",
];
test("each way an address can fail is said in its own words", () => {
  assert.equal(new Set(REFUSED.map(why => machineProblem(why, zh).text)).size, REFUSED.length);
  for (const why of REFUSED) assert.equal(machineProblem(why, zh).original, "", why);
  // Two things it may be, and removing it comes last.
  const cut = machineProblem(REFUSED[5], zh).text;
  assert.match(cut, /连接中断.*已移除.*先重新检查.*有没有本机.*再在这里移除/);
});

test("why a machine did not do it is said in the page's language, and unknown words are only folded away", () => {
  for (const known of [
    "connection refused",
    "studio cannot be reached",
    "studio cannot be reached: nothing answered at its address. Check that Tendly is running there and can be reached",
    "it did not answer in time",
    "its name could not be found; check the address",
    "it has no address this machine can reach",
    "studio no longer recognises this machine. Remove it here and pair again.",
    "this machine was paired anew",
    "it does not know this run; it may have been paired anew",
    "it could not be reached for the code",
    "no space left on device",
    "It runs a different version of Tendly. Update both.",
    "studio cannot be reached: the connection it keeps to this machine is down. It comes back by itself once that machine is on, Tendly runs there, and it reaches this one.",
    "studio is reached only by the connection it keeps to this machine, which a browser cannot use. Open its sessions here instead.",
    ...REFUSED,
  ]) {
    const { text, original } = machineProblem(known, zh);
    assert.match(text, /[一-龥]/, known);
    assert.equal(original, "", known);
    assert.doesNotMatch(text, /\{machine\}/, known);
  }
  assert.deepEqual(machineProblem("it answered 502 Bad Gateway", zh), {
    text: "原因不在常见情况里，详见原文。",
    original: "it answered 502 Bad Gateway",
  });
  assert.deepEqual(machineProblem(null, zh), { text: "", original: "" });
});

test("an answer that never came is told by the ticket: queued anew, moved, or going on", () => {
  const before = ticket(all.interrupted, { requirement_id: "q" });
  const shows = (target, now) => target.done({ tickets: [now] });
  assert.equal(shows(restarting(before), before), false);
  assert.equal(shows(restarting(before), { ...before, stage: "queued" }), true);
  assert.equal(shows(restarting(before), { ...before, machine: undefined }), true);
  assert.equal(shows(goingOn(before), before), false);
  assert.equal(shows(goingOn(before), ticket(all.continuing)), true);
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

test("a configuration sent without a speed is done whichever the ticket has", () => {
  const to = { provider: "codex", endpointId: "theirs", model: "", effort: "" };
  const done = (codex_fast, more) =>
    configuring(ticket(), { ...to, ...more }).done({ tickets: [ticket(undefined, { codex_fast })] });
  assert.ok(done(true) && done(false));
  assert.ok(done(true, { codex_fast: true }) && !done(false, { codex_fast: true }));
});
