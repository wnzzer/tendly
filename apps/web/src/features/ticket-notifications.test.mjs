import assert from "node:assert/strict";
import { test } from "node:test";
import { translate } from "../i18n/index.ts";
import {
  createTicketNoticeQueue,
  createTicketUpdateTracker,
  isTicketToastDismissSwipe,
  newTicketUpdates,
  ticketBatchCopy,
  ticketNoticeCopy,
  ticketNotificationContext,
  ticketUpdates,
  ticketUpdatesOutsideBrain,
} from "./ticket-notifications.ts";

const t = (key, values) => translate(key, "zh-CN", values);
const ticket = {
  id: "fix",
  requirement_id: "req",
  requirement_title: " 界面打磨\n和验收 ",
  key: "FIX2",
  stage: "running",
};
const brain = (tickets, requirements = [], id = "brain") => ({
  session: { id, title: "第一条消息 13569470000" },
  ticket_notices: tickets,
  requirement_notices: requirements,
});
const states = (change, requirements) => ticketUpdates([brain([{ ...ticket, ...change }], requirements)]);

test("routine changes and automatic checks do not announce", () => {
  for (const change of [
    { stage: "queued" },
    { activity: "starting" },
    { activity: "working", report: "progress" },
    { report: "waiting" },
    { activity: "waiting_for_approval" },
    { stage: "review", acceptance_running: true },
    { stage: "review", activity: "working" },
    { stage: "delivered", acceptance_failed: true },
    { stage: "cancelled", report: "blocked" },
  ]) {
    assert.deepEqual(states(change), [], JSON.stringify(change));
  }
  assert.deepEqual(states({}, [{ id: "req", status: "draft" }]), []);
});

test("important outcomes have short translated copy and actions matched to their targets", () => {
  const cases = [
    [{ stage: "review" }, "FIX2 等你验收", "去验收", "clipboard"],
    [{ report: "blocked" }, "FIX2 受阻", "查看", "shield"],
    [{ stall: "exited" }, "FIX2 受阻", "换端点", "shield"],
    [{ stall: "quota" }, "FIX2 受阻：额度用尽", "换端点", "shield"],
    [{ report: "failed", quota: true }, "FIX2 受阻：额度用尽", "查看", "shield"],
    [{ stage: "queued", start_failed: true, quota: true }, "FIX2 受阻：额度用尽", "换端点", "shield"],
    [{ stage: "review", acceptance_failed: true }, "FIX2 验收失败", "查看", "close"],
  ];
  for (const [change, title, action, icon] of cases) {
    const [update] = states(change);
    const copy = ticketNoticeCopy(update, t);
    assert.deepEqual([copy.title, copy.subtitle, copy.action, copy.icon], [title, "界面打磨 和验收", action, icon]);
  }
  const [done] = states({}, [{ id: "req", title: "界面打磨", status: "done" }]);
  assert.deepEqual(ticketNoticeCopy(done, t), {
    title: "需求完成",
    subtitle: "界面打磨",
    action: "查看",
    icon: "check",
    tone: "ok",
    clipped: false,
  });
  assert.equal(ticketNoticeCopy({ ...done, requirementTitle: "界".repeat(90) }, t).subtitle, "界".repeat(71) + "…");
});

test("only new outcomes outside the brain in view are announced and concurrent updates share one card", () => {
  const ready = states({ stage: "review" });
  const failed = states({ acceptance_failed: true });
  assert.deepEqual(newTicketUpdates(ready, ready), []);
  assert.deepEqual(newTicketUpdates([], ready, "brain"), []);
  assert.deepEqual(newTicketUpdates(ready, failed, "another"), failed);
  const updates = [
    ...failed,
    ...ticketUpdates([
      brain([{ ...ticket, id: "next", stage: "review" }], [{ id: "done", title: "完成", status: "done" }], "another"),
    ]),
  ];
  assert.equal(ticketBatchCopy(updates, t).title, "3 条更新");

  const queue = createTicketNoticeQueue();
  queue.add(updates);
  queue.reconcile(updates, "another");
  assert.deepEqual(queue.pending.value, failed);
  queue.reconcile([], undefined);
  assert.equal(queue.pending.value.length, 0);
});

const past = [
  { id: "old-1", title: "很久以前", status: "done" },
  { id: "old-2", title: "更早以前", status: "done" },
];
const ids = updates => updates.map(update => update.id);

test("requirements finished before the page opened are not news, however late the first answer comes", () => {
  const tracker = createTicketUpdateTracker();
  // The page is ready before the super agents have been read once.
  assert.deepEqual(tracker.take([]), []);
  assert.deepEqual(ids(tracker.take([brain([], past)])), []);
  const finished = [...past, { id: "new", title: "刚完成", status: "done" }];
  assert.deepEqual(ids(tracker.take([brain([], finished)])), ["new"], "one finished since is announced");
  assert.deepEqual(ids(tracker.take([brain([], finished)])), [], "and only once");
});

test("a super agent missing from an answer comes back without its history", () => {
  const tracker = createTicketUpdateTracker();
  const other = brain([], [{ id: "other-old", title: "别的", status: "done" }], "other");
  tracker.take([brain([], past), other]);
  assert.deepEqual(tracker.take([other]), []);
  assert.deepEqual(ids(tracker.current()), ["other-old"], "what is current leaves with it");
  assert.deepEqual(tracker.take([]), []);
  const finished = [...past, { id: "new", title: "期间完成", status: "done" }];
  assert.deepEqual(ids(tracker.take([brain([], finished), other])), ["new"], "only what finished meanwhile");
  tracker.reset();
  assert.deepEqual(tracker.take([brain([], finished), other]), [], "signed in again, all of it is history");
});

test("a pending approval is announced on the first answer, and again when its super agent comes back", () => {
  const approval = { id: "ask", session_id: "worker", title: "Bash", options: [] };
  const asking = brain([{ ...ticket, approvals: [approval] }], past);
  const tracker = createTicketUpdateTracker();
  // The page is ready first; the history beside the approval stays quiet.
  assert.deepEqual(tracker.take([]), []);
  assert.deepEqual(
    tracker.take([asking]).map(update => update.kind),
    ["approval"],
  );
  assert.deepEqual(tracker.take([asking]), []);
  tracker.take([]);
  assert.deepEqual(
    tracker.take([asking]).map(update => update.kind),
    ["approval"],
  );
});

test("the current super agent suppresses all its ticket notices whenever the page is visible", () => {
  const updates = [
    ...states({ stage: "review" }),
    ...ticketUpdates([brain([{ ...ticket, id: "other-fix", report: "blocked" }], [], "another")]),
    ...ticketUpdates([brain([], [{ id: "done", title: "完成", status: "done" }])]),
  ];
  const visible = ticketNotificationContext("visible", "brain");
  assert.equal(visible.channel, "page");
  assert.deepEqual(newTicketUpdates([], updates, visible.watchedBrain), [updates[1]]);
  assert.deepEqual(newTicketUpdates([], updates, ticketNotificationContext("visible").watchedBrain), updates);
  const background = ticketNotificationContext("hidden", "brain");
  assert.equal(background.channel, "desktop");
  assert.deepEqual(newTicketUpdates([], updates, background.watchedBrain), updates);

  const queue = createTicketNoticeQueue();
  queue.add(updates);
  queue.reconcile(updates, visible.watchedBrain);
  assert.deepEqual(queue.pending.value, [updates[1]]);
  queue.clear();
});

test("mobile dismissal needs a deliberate upward swipe and review stays until dismissed", context => {
  const start = { x: 100, y: 44 };
  assert.equal(isTicketToastDismissSwipe(start, { x: 105, y: 16 }), true);
  assert.equal(isTicketToastDismissSwipe(start, { x: 100, y: 17 }), false);
  assert.equal(isTicketToastDismissSwipe(start, { x: 140, y: 12 }), false);
  assert.equal(isTicketToastDismissSwipe(start, { x: 100, y: 92 }), false);

  context.mock.timers.enable({ apis: ["setTimeout"] });
  const queue = createTicketNoticeQueue();
  const updates = states({ stage: "review" }, [{ id: "done", title: "完成", status: "done" }]);
  queue.add(updates);
  context.mock.timers.tick(3999);
  assert.deepEqual(queue.pending.value, updates);
  context.mock.timers.tick(1);
  assert.deepEqual(queue.pending.value, [updates[0]]);
  queue.clear();
  assert.deepEqual(queue.pending.value, []);
});

test("approval copy names the native command and requirement instead of the brain conversation", () => {
  const approval = {
    session_id: "worker",
    id: "native-1",
    title: "Approve native command",
    text: '{"command":"git push origin feat/x"}',
    scope: { command: "git push origin feat/x" },
    choices: ["accept", "decline"],
  };
  const [update] = states({ approvals: [approval] });
  assert.equal(update.kind, "approval");
  assert.equal(update.id, "worker:native-1");
  assert.equal(update.approval, approval);
  const notice = ticketNoticeCopy(update, t);
  assert.equal(notice.title, "FIX2 等你审批：git push origin feat/x");
  assert.equal(notice.subtitle, "界面打磨 和验收");

  const [main] = ticketUpdates([{ ...brain([]), approvals: [approval] }]);
  assert.equal(ticketNoticeCopy(main, t).title, "超级 Agent 等你审批：git push origin feat/x");
});

test("approval copy says when the command is cut in it", () => {
  const notice = (text, scope) =>
    ticketNoticeCopy(
      states({
        approvals: [{ session_id: "w", id: "1", title: "Run", text, scope, choices: ["accept", "decline"] }],
      })[0],
      t,
    );
  const long = "echo " + "x".repeat(115);
  assert.equal(notice(long, { command: long }).clipped, false);
  assert.ok(notice(long, { command: long }).title.endsWith(long));
  assert.equal(notice(long, { command: `${long}y && rm -rf build` }).clipped, true);
  // Already cut by the server, with nothing to restore it from.
  assert.equal(notice("not json", { command: `${"y".repeat(400)}…` }).clipped, true);
  assert.equal(ticketBatchCopy(states({ stage: "review" }), t).clipped, false);
});

test("a worker approval is shown in ordinary chat and hidden when its super agent is in view", () => {
  const updates = states({
    approvals: [
      {
        session_id: "worker",
        id: "native-2",
        title: "Approve native command",
        text: "git push origin feat/x",
        choices: ["accept", "decline"],
      },
    ],
  });
  const queue = createTicketNoticeQueue();
  queue.add(newTicketUpdates([], updates, undefined));
  assert.deepEqual(ticketUpdatesOutsideBrain(queue.pending.value), updates);
  assert.deepEqual(ticketUpdatesOutsideBrain(queue.pending.value, "another"), updates);
  assert.deepEqual(ticketUpdatesOutsideBrain(queue.pending.value, "brain"), []);
  assert.deepEqual(newTicketUpdates([], updates, "brain"), []);
  queue.reconcile(updates, "brain");
  assert.deepEqual(queue.pending.value, []);
});
