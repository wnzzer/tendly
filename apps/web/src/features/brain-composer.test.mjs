import { test } from "node:test";
import assert from "node:assert/strict";
import { brainCandidates, brainTargets, choiceStands, repliesTo } from "./brain-targets.ts";
import { brainReceipts, deliveryToast, withBrainReceipts, withdrawable } from "./brain-delivery.ts";

const at = minutes => new Date(Date.UTC(2026, 11, 1, 0, minutes)).toISOString();
const views = [
  {
    requirement: { id: "r1", title: "超级 Agent 会话 UI 美化", status: "active", updated_at: at(1) },
    tickets: [
      { id: "t1", key: "A", title: "投递提示规则", stage: "running", session_id: "w1", updated_at: at(5) },
      { id: "t2", key: "B", title: "目标 chip 选择器", stage: "running", session_id: "w2", updated_at: at(3) },
      { id: "t3", key: "C", title: "旧方案", stage: "delivered", session_id: "w3", updated_at: at(9) },
    ],
  },
  {
    requirement: { id: "r2", title: "Gemini 登录排查", status: "active", updated_at: at(2) },
    tickets: [{ id: "t4", key: "A", title: "查清未登录原因", stage: "review", session_id: "w4", updated_at: at(4) }],
  },
];
const targets = brainTargets(views);
const values = list => list.map(target => target.value);

test("targets name tickets by key and title, under their requirement", () => {
  assert.deepEqual(values(targets), [
    "requirement:r1",
    "ticket:t1",
    "ticket:t2",
    "ticket:t3",
    "requirement:r2",
    "ticket:t4",
  ]);
  const ticket = targets.find(target => target.value === "ticket:t1");
  assert.equal(ticket.label, "A · 投递提示规则");
  assert.equal(ticket.requirement, "超级 Agent 会话 UI 美化");
  assert.deepEqual(ticket.ref, { kind: "ticket", id: "t1" });
  assert.equal(ticket.worker, true);
});

test("a ticket key or title phrase offers that object; closed objects are never offered", () => {
  assert.deepEqual(values(brainCandidates("B 那边进度如何", targets, [])), ["ticket:t2"]);
  // The same key in two requirements: both, for the person to choose.
  assert.deepEqual(values(brainCandidates("A 先停一下", targets, [])), ["ticket:t1", "ticket:t4"]);
  assert.deepEqual(values(brainCandidates("投递提示规则改成轻量", targets, [])), ["ticket:t1"]);
  assert.deepEqual(values(brainCandidates("旧方案还要吗", targets, [])), []);
  // A lowercase letter inside English prose is not a key.
  assert.deepEqual(values(brainCandidates("a quick question", targets, [])), []);
});

test("pronouns follow focus, then recent objects, then the most recently active", () => {
  assert.deepEqual(values(brainCandidates("这个先放一放", targets, [], "r2")), ["requirement:r2", "ticket:t4"]);
  assert.deepEqual(values(brainCandidates("继续", targets, [], "r1")), ["ticket:t1", "ticket:t2"]);
  assert.deepEqual(values(brainCandidates("刚才那个怎么样了", targets, ["ticket:t2", "ticket:t3"], "r1")), [
    "ticket:t2",
  ]);
  assert.deepEqual(values(brainCandidates("这个需求整体延后", targets, [], "r1")), ["requirement:r1"]);
  assert.deepEqual(values(brainCandidates("刚才那个呢", targets, [])), ["ticket:t1", "ticket:t4", "ticket:t2"]);
  assert.deepEqual(values(brainCandidates("新需求：做个导出功能", targets, ["ticket:t1"])), []);
  assert.deepEqual(values(brainCandidates("", targets, ["ticket:t1"])), []);
});

test("at most three candidates", () => {
  const many = brainTargets([
    {
      requirement: { id: "r", title: "批量", status: "active", updated_at: at(0) },
      tickets: ["A", "B", "C", "D", "E"].map((key, index) => ({
        id: key,
        key,
        title: `接口 ${key}`,
        stage: "running",
        session_id: `w${key}`,
        updated_at: at(index),
      })),
    },
  ]);
  assert.equal(brainCandidates("这个先停一下", many, [], "r").length, 3);
});

test("only an out-of-the-ordinary delivery raises a toast", () => {
  const receipt = delivery => ({ delivery, text: "hi", target: "R › A" });
  assert.equal(deliveryToast("m", receipt("delivered")), undefined);
  assert.equal(deliveryToast("m", receipt("steered")), undefined);
  for (const [delivery, tone] of [
    ["queued", "info"],
    ["parked", "warning"],
    ["uncertain", "warning"],
    ["closed", "danger"],
    ["failed", "danger"],
  ])
    assert.equal(deliveryToast("m", receipt(delivery))?.tone, tone, delivery);
  assert.equal(
    deliveryToast("m", { ...receipt("closed"), reason: "Ticket was cancelled" }).text,
    "Ticket was cancelled",
  );
});

test("each sent message carries its status; a worker-directed one is placed where it was sent", () => {
  const draft = { text: "" };
  const records = brainReceipts(draft);
  assert.equal(brainReceipts(draft), records);
  const items = [
    { type: "message", role: "assistant", id: "a1", text: "hello" },
    { type: "message", role: "user", id: "u1", text: "to brain" },
    { type: "message", role: "assistant", id: "a2", text: "ok" },
  ];
  records.set("u1", { delivery: "delivered", text: "to brain" });
  records.set("w1", { delivery: "queued", text: "to ticket", target: "R › A", after: "a1" });
  records.set("x1", { delivery: "closed", text: "refused", target: "R › C", after: "a1" });
  const shown = withBrainReceipts(items, records);
  assert.deepEqual(
    shown.map(item => [item.id, item.sent?.delivery, item.sent?.target]),
    [
      ["a1", undefined, undefined],
      ["w1", "queued", "R › A"],
      ["u1", "delivered", undefined],
      ["a2", undefined, undefined],
    ],
  );
  assert.equal(withBrainReceipts(items, new Map()), items);
});

// The two misroutes the person met (ROUTE-FIX). The titles here are stand-ins
// sharing words with the drafts, as the real ones did.
const misroute = brainTargets([
  {
    requirement: { id: "r9", title: "0.1.152 发版", status: "active", updated_at: at(1) },
    tickets: [
      // Queued, so no worker session yet: a message to it would only park.
      {
        id: "ci",
        key: "CI-REUSE",
        title: "复审会话复用 main 的 CI 结果",
        stage: "queued",
        session_id: null,
        updated_at: at(8),
      },
      {
        id: "tz",
        key: "TOPAZ-404",
        title: "TOPAZ 提交后查询失败排查",
        stage: "review",
        session_id: "wz",
        updated_at: at(7),
      },
      { id: "td", key: "TOPAZ-405", title: "提交接口重试", stage: "delivered", session_id: "wd", updated_at: at(6) },
    ],
  },
]);

test("case 1: a new topic that shares a word with a queued ticket's title offers no ticket", () => {
  const draft = "有个问题 就是坏掉的会话 好像不会修复";
  assert.deepEqual(values(brainCandidates(draft, misroute, ["ticket:ci"], "r9")), []);
  assert.deepEqual(values(brainCandidates(draft, misroute, ["ticket:ci"], "r9", true)), []);
  // A ticket with no worker session is never offered, even by its key or pronouns.
  assert.equal(misroute.find(target => target.value === "ticket:ci").worker, false);
  assert.deepEqual(values(brainCandidates("CI-REUSE 怎么还在排队", misroute, [])), []);
  assert.ok(!values(brainCandidates("刚才那个呢", misroute, ["ticket:ci"])).includes("ticket:ci"));
});

test("case 2: right after the brain relays a ticket's conclusion, the follow-up stays with the brain", () => {
  const draft = "是不是提交成功但查询失败";
  // Words shared with the ticket's title are not a reference.
  assert.deepEqual(values(brainCandidates(draft, misroute, ["ticket:tz"], "r9", true)), []);
  // Nor is a pronoun once the brain has spoken: "this" is what it just said.
  assert.deepEqual(values(brainCandidates("这个是不是提交成功但查询失败", misroute, ["ticket:tz"], "r9", true)), []);
  // Naming the ticket still offers it, and only offers it.
  assert.deepEqual(values(brainCandidates("TOPAZ-404 是不是提交成功", misroute, [], "r9", true)), ["ticket:tz"]);
  // A delivered ticket is never offered.
  assert.deepEqual(values(brainCandidates("TOPAZ-405 还要改吗", misroute, [])), []);
});

test("an explicit choice of a ticket lapses once the brain speaks after it", () => {
  assert.equal(choiceStands(undefined, "a1"), false);
  assert.equal(choiceStands({ value: "ticket:tz", brainTurn: "a1" }, "a1"), true);
  // The brain relayed the ticket's conclusion: the next message is for it.
  assert.equal(choiceStands({ value: "ticket:tz", brainTurn: "a1" }, "a2"), false);
  // Until its conversation is read, nothing says that it spoke.
  assert.equal(choiceStands({ value: "ticket:tz", brainTurn: "a1" }, undefined), true);
  assert.equal(choiceStands({ value: "ticket:tz" }, "a2"), true);
  assert.equal(choiceStands({ value: "ticket:tz", brainTurn: "" }, "a1"), false, "its first words count");
  // Choosing the super agent itself never lapses.
  assert.equal(choiceStands({ value: "", brainTurn: "a1" }, "a2"), true);
});

const said = (id, role = "assistant", extra) => ({ type: "message", id, role, text: id, ...extra });
const turn = (id, status = "running") => ({ type: "turn", id, status });
const steered = id => said(id, "user", { steered: true });

/** Whether a choice made after `a1`, held for `m1`, stands once `events` are read, at once or one by one. */
const stands = events => {
  const choice = { value: "ticket:tz", brainTurn: "a1", held: ["m1"] },
    at = read => {
      const replies = repliesTo(read, choice.held);
      const last = read.findLast(
        ({ type, role, id }) => type === "message" && role === "assistant" && !replies.has(id),
      );
      return choiceStands(choice, last?.id ?? "");
    };
  const from = events.findIndex(({ id }) => id === "a1") + 1;
  const seen = events.slice(from).every((_, index) => at(events.slice(0, from + index + 1)));
  assert.equal(at(events), seen, "read back at once as seen one by one");
  return seen;
};

test("a choice held for a message sent on to the brain stands through the reply to it, and no other", () => {
  const before = [turn("m0"), said("a1"), turn("m0", "completed")],
    reply = [said("m1", "user"), turn("m1"), said("a2"), said("a3"), turn("m1", "completed")],
    other = [said("r1", "user"), turn("r1"), said("b1"), turn("r1", "completed")];
  assert.equal(stands([...before, ...reply.slice(0, 3)]), true, "being answered");
  assert.equal(stands([...before, ...reply]), true, "answered");
  assert.equal(stands([...before, ...other]), false, "something else, and no reply yet");
  assert.equal(stands([...before, ...other, ...reply]), false, "something else, then the reply");
  assert.equal(stands([...before, ...reply, ...other]), false, "the reply, then something else");
  // Nothing was said to it: what is said next is no reply to it either.
  const silent = [...before, ...reply.slice(0, 2), turn("m1", "failed")];
  assert.equal(stands([...silent, ...other]), false);
});

test("read into a running turn, a message is answered by what that turn says after it", () => {
  const running = [turn("m0"), said("a1")],
    rest = [steered("m1"), said("a2"), turn("m0", "completed")];
  assert.equal(stands([...running, ...rest]), true);
  assert.equal(stands([...running, said("b1"), ...rest]), false, "said before it");
  assert.equal(stands([...running, ...rest, turn("m2"), said("b1")]), false, "said in the next turn");
  // What it was in the middle of saying is not the reply, but was said by then.
  const half = said("a1", "assistant", { delta: true });
  assert.equal(stands([turn("m0"), half, steered("m1"), half, said("a2")]), true);
});

test("left unread by the running turn, a message is answered by its own, or along with the one before it", () => {
  const into = [turn("m0"), said("a1"), steered("s1"), steered("m1"), turn("m0", "completed")];
  for (const opened of ["m1", "s1"]) {
    const next = [...into, turn(opened), said("a2")];
    assert.equal(stands(next), true, opened);
    assert.equal(stands([...next, turn(opened, "completed"), said("b1")]), false, opened);
  }
  // A client that went away never ends its turn.
  assert.deepEqual([...repliesTo([steered("m1"), { type: "exit" }, said("b1")], ["m1"])], []);
});

test("a reply that began further back than what is read is told by the turn that ends here", () => {
  const tail = [said("a2"), turn("m1", "completed"), turn("m2"), said("b1")];
  assert.deepEqual([...repliesTo(tail, ["m1"])], ["a2"]);
  assert.deepEqual([...repliesTo(tail, ["m0"])], []);
  assert.deepEqual([...repliesTo(tail)], []);
});

test("a ticket-directed message can be withdrawn only while Tendly still holds it", () => {
  for (const delivery of ["queued", "parked"]) assert.equal(withdrawable(delivery), true, delivery);
  for (const delivery of ["delivered", "steered", "uncertain", "closed", "withdrawn", "failed"])
    assert.equal(withdrawable(delivery), false, delivery);
  assert.equal(deliveryToast("m", { delivery: "withdrawn", text: "x" }), undefined);
  const records = new Map([
    ["w1", { delivery: "parked", text: "to ticket", target: "R › CI-REUSE", targetRef: { kind: "ticket", id: "ci" } }],
  ]);
  const [row] = withBrainReceipts([], records);
  assert.deepEqual(row.sent, { delivery: "parked", target: "R › CI-REUSE", ticket: true });
});
