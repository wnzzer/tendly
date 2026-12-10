import { test } from "node:test";
import assert from "node:assert/strict";
import { brainTargets } from "./brain-targets.ts";
import { brainReceipts, withBrainReceipts } from "./brain-delivery.ts";
import { conversationView } from "./chat-model.ts";
import {
  MAX_MENTIONS,
  addMention,
  dropHashQuery,
  hashQuery,
  mentionLabel,
  mentionOf,
  mentionOptions,
  removeMention,
  validMentions,
  withMentionAction,
} from "./brain-mentions.ts";
import { sourceText } from "../source-text.mjs";

const at = minutes => new Date(Date.UTC(2026, 11, 1, 0, minutes)).toISOString();
const views = [
  {
    requirement: { id: "r1", title: "飞书对接", status: "active", updated_at: at(1) },
    tickets: [
      { id: "t1", key: "A-1", title: "接口梳理", stage: "delivered", session_id: "w1", updated_at: at(5) },
      { id: "t2", key: "A-2", title: "对接文档", stage: "review", session_id: "w2", updated_at: at(3) },
    ],
  },
  {
    requirement: { id: "r2", title: "积分零头", status: "active", updated_at: at(2) },
    tickets: [{ id: "t3", key: "B-1", title: "规则", stage: "running", session_id: "w3", updated_at: at(4) }],
  },
];
const targets = brainTargets(views);
const ref = (kind, id) => ({ kind, id });

test("a reference is added once, at most four, and only to a ticket or requirement", () => {
  let list = [];
  for (const id of ["t1", "t2", "t1"]) list = addMention(list, ref("ticket", id)).list;
  assert.deepEqual(list, [ref("ticket", "t1"), ref("ticket", "t2")]);
  assert.deepEqual(addMention(list, ref("session", "w1")), { list, full: false });
  list = addMention(list, ref("requirement", "r1")).list;
  list = addMention(list, ref("requirement", "r2")).list;
  assert.equal(list.length, MAX_MENTIONS);
  const refused = addMention(list, ref("ticket", "t3"));
  assert.equal(refused.full, true);
  assert.deepEqual(refused.list, list);
  assert.deepEqual(removeMention(list, ref("ticket", "t1"))[0], ref("ticket", "t2"));
});

test("# at the caret opens a search; the query is taken out when a reference is chosen", () => {
  assert.deepEqual(hashQuery("#", 1), { start: 0, query: "" });
  assert.deepEqual(hashQuery("look at #A-", 11), { start: 8, query: "A-" });
  assert.equal(hashQuery("issue#3", 7), undefined, "a # inside a word is text");
  assert.equal(hashQuery("#A done", 7), undefined, "a space ends the query");
  assert.equal(dropHashQuery("look at #A- now", 8, 11), "look at  now");
});

test("the search lists requirements first, open before finished, and skips what is referenced", () => {
  const all = mentionOptions(targets, "", []);
  assert.deepEqual(
    all.map(option => option.value),
    ["requirement:r1", "requirement:r2", "ticket:t2", "ticket:t3", "ticket:t1"],
  );
  assert.deepEqual(
    mentionOptions(targets, "a-", []).map(option => option.value),
    ["ticket:t2", "ticket:t1"],
  );
  // A ticket is found by its requirement's title too.
  assert.ok(mentionOptions(targets, "飞书", []).some(option => option.value === "ticket:t2"));
  assert.ok(!mentionOptions(targets, "", [ref("ticket", "t2")]).some(option => option.value === "ticket:t2"));
});

test("a chip is named from the ledger the composer holds", () => {
  const ticket = mentionOf(targets, ref("ticket", "t2"));
  assert.deepEqual(ticket, {
    ref: ref("ticket", "t2"),
    key: "A-2",
    title: "对接文档",
    state: "review",
    requirement_ref: ref("requirement", "r1"),
    requirement_title: "飞书对接",
  });
  assert.equal(mentionLabel(ticket), "A-2 · 对接文档");
  assert.equal(mentionLabel(mentionOf(targets, ref("requirement", "r2"))), "积分零头");
  assert.equal(mentionOf(targets, ref("ticket", "gone")), undefined);
});

test("a stored message shows its references; malformed ones are dropped", () => {
  const mention = { ref: ref("ticket", "t2"), key: "A-2", title: "对接文档", state: "review" };
  assert.deepEqual(validMentions([mention, { ref: ref("session", "s"), title: "x", state: "y" }, null, 3]), [mention]);
  assert.deepEqual(validMentions("nope"), []);
  const { items } = conversationView([
    { type: "message", id: "m1", role: "user", text: "写文档", mentions: [mention] },
    { type: "message", id: "m2", role: "user", text: "plain" },
  ]);
  assert.deepEqual(items[0].mentions, [mention]);
  assert.equal(items[1].mentions, undefined);
});

test("a message not yet in the transcript shows the references it was sent with", () => {
  const draft = { text: "" };
  const records = brainReceipts(draft);
  const mention = mentionOf(targets, ref("ticket", "t2"));
  records.set("m1", { delivery: "queued", text: "写文档", mentions: [mention] });
  const [row] = withBrainReceipts([], records);
  assert.deepEqual(row.mentions, [mention]);
  // Once the transcript has it, its own snapshot wins.
  const own = { ...mention, title: "改名后" };
  const [kept] = withBrainReceipts(
    [{ type: "message", role: "user", id: "m1", text: "写文档", mentions: [own] }],
    records,
  );
  assert.deepEqual(kept.mentions, [own]);
});

test("rows offer Reference in chat ahead of anything dangerous", () => {
  const menu = withMentionAction({
    menu: [
      { id: "open", label: "Open session" },
      { id: "cancel", label: "Cancel ticket", danger: true },
    ],
  }).menu.map(action => action.id);
  assert.deepEqual(menu, ["open", "mention", "cancel"]);
  const pane = sourceText(new URL("./OrchestratorPane.vue", import.meta.url));
  assert.match(pane, /withMentionAction\(rowActions\(ticket\)\)/);
  assert.match(pane, /requirementActions\(view\)/);
});

test("the composer sends references apart from its target and clears them after", () => {
  const pane = sourceText(new URL("./ChatSessionPane.vue", import.meta.url));
  assert.match(pane, /target_ref: pending\.targetRef,/);
  assert.match(pane, /mentions: pending\.mentions/);
  assert.match(pane, /target\.pending\.mentions = \[\.\.\.mentionList\.value\];\s*mentionList\.value = \[\];/);
});

test("the # list takes its keys in the composer's own handler, before Enter can send", () => {
  const pane = sourceText(new URL("./ChatSessionPane.vue", import.meta.url));
  const composer = pane.slice(pane.indexOf("function keydown(event: KeyboardEvent)"));
  assert.match(composer, /^[\s\S]*?hashOpen\.value &&[\s\S]*?if \(event\.key !== "Enter"\) return;/);
  const pane2 = pane.slice(
    pane.indexOf("function paneKeydown("),
    pane.indexOf("function keydown(event: KeyboardEvent)"),
  );
  assert.doesNotMatch(pane2, /hashOpen/);
});
