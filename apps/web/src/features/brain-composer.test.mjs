import { test } from "node:test";
import assert from "node:assert/strict";
import { brainCandidates, brainTargets } from "./brain-targets.ts";
import { brainReceipts, deliveryToast, withBrainReceipts } from "./brain-delivery.ts";

const at = minutes => new Date(Date.UTC(2026, 11, 1, 0, minutes)).toISOString();
const views = [
  {
    requirement: { id: "r1", title: "超级 Agent 会话 UI 美化", status: "active", updated_at: at(1) },
    tickets: [
      { id: "t1", key: "A", title: "投递提示规则", stage: "running", updated_at: at(5) },
      { id: "t2", key: "B", title: "目标 chip 选择器", stage: "queued", updated_at: at(3) },
      { id: "t3", key: "C", title: "旧方案", stage: "delivered", updated_at: at(9) },
    ],
  },
  {
    requirement: { id: "r2", title: "Gemini 登录排查", status: "active", updated_at: at(2) },
    tickets: [{ id: "t4", key: "A", title: "查清未登录原因", stage: "review", updated_at: at(4) }],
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
        updated_at: at(index),
      })),
    },
  ]);
  assert.equal(brainCandidates("接口那几张票", many, []).length, 3);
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
