import { afterEach, test } from "node:test";
import assert from "node:assert/strict";
import { reactive } from "vue";
import { KEEP_EVERY, dropKept, flushKept, keep, readKept } from "./chat-storage.ts";
import { createChatDraftStore, pendingMessageRetry, takeSent } from "./chat-model.ts";
import { stageOf, step, wordsOf } from "./message-delivery.ts";
import { messageQueue } from "./message-queue.ts";

/** A store that counts what is written to it. */
function store({ full = false } = {}) {
  const entries = new Map();
  const made = {
    entries,
    writes: 0,
    full,
    getItem: key => entries.get(key) ?? null,
    removeItem: key => void entries.delete(key),
    setItem(key, value) {
      made.writes++;
      if (made.full) throw new DOMException("full", "QuotaExceededError");
      entries.set(key, value);
    },
  };
  globalThis.sessionStorage = made;
  return made;
}
afterEach(() => {
  flushKept();
  delete globalThis.sessionStorage;
});
const text = kept => [...kept.entries.values()].join();
const endpoint = { endpoint_profile_id: "work", configuration_revision: 3 };
const pending = (more = {}) => ({
  id: "m1",
  content: "hello",
  text: "hello",
  state: "sending",
  profileId: "work",
  configurationRevision: 3,
  ...more,
});

test("typing writes once in a while, and leaving the page writes the rest", t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const kept = store(),
    draft = createChatDraftStore(true).get("typing");
  for (const word of ["a", "ab", "abc"]) draft.text = word;
  assert.equal(kept.writes, 0);
  t.mock.timers.tick(KEEP_EVERY);
  assert.equal(kept.writes, 1);
  assert.equal(readKept("draft", "typing").text, "abc");
  draft.text = "abcd";
  flushKept();
  assert.equal(readKept("draft", "typing").text, "abcd");
  t.mock.timers.tick(KEEP_EVERY);
  assert.equal(kept.writes, 2, "and not again");
});

test("whom a draft is for is kept with it, at once and before its first word", async () => {
  store();
  const recipient = { value: "ticket:t1", brainTurn: "a1", label: "Plan › T-1" },
    before = createChatDraftStore(true).get("addressed");
  before.recipient = recipient;
  await Promise.resolve();
  assert.deepEqual(readKept("draft", "addressed").recipient, recipient);
  before.text = "for the ticket";
  before.passedOver = { value: "ticket:t2", label: "T-2", why: "joined" };
  flushKept();
  const after = createChatDraftStore(true).get("addressed");
  assert.deepEqual(
    [after.text, after.recipient, after.passedOver],
    ["for the ticket", recipient, { value: "ticket:t2", label: "T-2", why: "joined" }],
  );
});

test("where the conversation was when the recipient was chosen is kept with it", async () => {
  store();
  const recipient = { value: "ticket:t1", at: 7, label: "Plan › T-1" };
  createChatDraftStore(true).get("placed").recipient = recipient;
  await Promise.resolve();
  assert.deepEqual({ ...createChatDraftStore(true).get("placed").recipient }, recipient);
});

test("a message sent on is kept with the draft, also before anything is written", async () => {
  store();
  const before = createChatDraftStore(true).get("redirected");
  before.redirected = ["m1"];
  flushKept();
  const after = createChatDraftStore(true).get("redirected");
  assert.deepEqual(after.redirected, ["m1"]);
  after.recipient = { value: "ticket:t1", brainTurn: "a1", held: ["m1"] };
  await Promise.resolve();
  assert.deepEqual(createChatDraftStore(true).get("redirected").recipient.held, ["m1"]);
});

test("a draft kept before it had a recipient still reads, and what is no recipient is none", () => {
  const kept = store();
  for (const [id, extra] of [
    ["old", {}],
    ["broken", { recipient: { value: 5 }, passedOver: { value: "ticket:t1", why: "?" } }],
    ["other", { recipient: "ticket:t1", passedOver: null }],
  ]) {
    kept.entries.set(
      `tendly.chat.draft.${id}`,
      JSON.stringify({ version: 1, value: { text: "old words", attachments: [{ name: "a", path: "/a" }], ...extra } }),
    );
    const draft = createChatDraftStore(true).get(id);
    assert.equal(draft.text, "old words", id);
    assert.equal(draft.attachments.length, 1, id);
    assert.deepEqual([draft.recipient, draft.passedOver], [undefined, undefined], id);
  }
});

test("a message sent is kept at once, not with the next letter", async () => {
  store();
  const draft = createChatDraftStore(true).get("sent");
  draft.text = "hello";
  draft.pending = pending();
  await Promise.resolve();
  assert.equal(readKept("draft", "sent").pending.id, "m1");
});

test("an empty composer keeps nothing", () => {
  const kept = store(),
    draft = createChatDraftStore(true).get("empty");
  draft.text = "words";
  flushKept();
  assert.equal(kept.entries.size, 1);
  draft.text = "";
  flushKept();
  assert.equal(kept.entries.size, 0);
});

test("a message on its way at the reload may have been sent, and keeps its words and files", () => {
  store();
  const before = createChatDraftStore(true).get("cut"),
    file = { path: "shot.png", name: "shot.png", bytes: 1 },
    reference = { offset: 0, ref: { kind: "ticket", id: "t1" } };
  before.text = "hello";
  before.attachments = [file];
  before.references = [reference];
  before.pending = pending();
  takeSent(before);
  before.text = "typed since";
  flushKept();
  const after = createChatDraftStore(true).get("cut");
  // Not in the composer: from there they would go as another message.
  assert.equal(after.text, "typed since");
  const { item } = wordsOf(after, "m1");
  assert.equal(item.text, "hello");
  assert.deepEqual(item.attachments, [file]);
  assert.deepEqual(item.references, [reference]);
  assert.equal(stageOf(after, "m1"), "unknown");
  assert.equal(after.pending.state, "unknown");
  assert.match(after.notice, /may have been sent/);
  assert.deepEqual(pendingMessageRetry(after, endpoint), { id: "m1", content: "hello" });
});

test("a steer on its way at the reload is kept with its id; one refused or accepted is not", () => {
  store();
  const before = createChatDraftStore(true).get("steer");
  before.sent = [
    { id: "s1", content: "join", state: "sending", request: { item: { id: "s1", text: "join" }, after: 4 } },
    { id: "s2", content: "no", state: "failed" },
    { id: "s3", content: "yes", state: "accepted" },
  ];
  flushKept();
  const { sent } = createChatDraftStore(true).get("steer");
  assert.deepEqual(
    sent.map(({ id, state }) => [id, state]),
    [["s1", "unknown"]],
  );
  assert.equal(sent[0].request.item.id, "s1");
});

test("set aside, a message still has its words after a reload, and only removing it clears them", () => {
  const kept = store(),
    before = createChatDraftStore(true).get("aside");
  before.text = "hello";
  before.pending = pending();
  takeSent(before);
  step(before, "m1", "lost", { reason: "Gone" });
  step(before, "m1", "letGo", { place: "a" });
  flushKept();
  const after = createChatDraftStore(true).get("aside");
  assert.equal(after.pending, undefined);
  assert.equal(stageOf(after, "m1"), "aside");
  assert.equal(wordsOf(after, "m1").item.text, "hello");
  assert.equal(after.sent[0].place, "a");
  step(after, "m1", "remove");
  flushKept();
  assert.equal(kept.entries.size, 0);
});

test("a try after a lost one is still uncertain after a reload", () => {
  store();
  const before = createChatDraftStore(true).get("twice");
  before.pending = pending();
  step(before, "m1", "lost");
  step(before, "m1", "retry");
  flushKept();
  const after = createChatDraftStore(true).get("twice");
  step(after, "m1", "retry");
  assert.equal(step(after, "m1", "refused", { reason: "Too many requests" }), "unknown");
});

test("an answer that comes after the session was deleted brings nothing back", () => {
  const kept = store();
  messageQueue.push("late", { id: "q1", text: "secret" });
  const item = messageQueue.shift("late");
  const drafts = createChatDraftStore(true);
  drafts.get("late").text = "words";
  flushKept();
  messageQueue.forget("late");
  drafts.forget("late");
  messageQueue.putBack("late", item, { why: "refused", reason: "No such session" });
  drafts.get("late").text = "secret";
  flushKept();
  assert.equal(kept.entries.size, 0);
});

test("a queue comes back paused, a refused message with its reason", () => {
  store();
  const entry = [
    { id: "1", text: "no", held: { why: "refused", reason: "Too long" } },
    { id: "2", text: "later", held: { why: "busy" }, retried: true },
    { id: "3", text: "last" },
    { nothing: true },
  ];
  sessionStorage.setItem("tendly.chat.queue.back", JSON.stringify({ version: 1, value: entry }));
  assert.deepEqual(
    messageQueue.get("back").map(({ id, held, retried }) => [id, held.why, retried]),
    [
      ["1", "refused", undefined],
      ["2", "reloaded", undefined],
      ["3", "reloaded", undefined],
    ],
  );
  messageQueue.resume("back");
  assert.deepEqual(
    messageQueue.get("back").map(({ held }) => held?.why),
    ["refused", undefined, undefined],
  );
});

test("a deleted session leaves nothing, and what still holds its draft writes nothing more", () => {
  const kept = store(),
    drafts = createChatDraftStore(true),
    draft = drafts.get("gone");
  draft.text = "secret plan";
  messageQueue.push("gone", { id: "1", text: "queued plan" });
  flushKept();
  assert.match(text(kept), /secret plan/);
  assert.match(text(kept), /queued plan/);
  drafts.forget("gone");
  messageQueue.forget("gone");
  draft.text = "typed after";
  flushKept();
  assert.equal(kept.entries.size, 0);
});

test("a store that is full, blocked or holds nonsense changes nothing about writing", () => {
  const kept = store(),
    draft = createChatDraftStore(true).get("full");
  draft.text = "old";
  flushKept();
  kept.full = true;
  draft.text = "new";
  assert.doesNotThrow(flushKept);
  assert.equal(draft.text, "new");
  assert.equal(kept.entries.size, 0, "the older state does not come back instead");

  Object.defineProperty(globalThis, "sessionStorage", {
    configurable: true,
    get() {
      throw new DOMException("blocked", "SecurityError");
    },
  });
  const blocked = createChatDraftStore(true).get("blocked");
  blocked.text = "typed";
  assert.doesNotThrow(flushKept);
  assert.equal(blocked.text, "typed");
  delete globalThis.sessionStorage;

  const odd = store();
  for (const value of ["{", "null", '{"version":0,"value":{"text":"x"}}', '{"version":1,"value":5}']) {
    odd.entries.set("tendly.chat.draft.odd", value);
    assert.deepEqual(createChatDraftStore(true).get("odd"), { text: "" });
  }
});

test("an entry dropped before its write is due is not written", () => {
  const kept = store(),
    source = reactive({ text: "" });
  keep(
    "draft",
    "dropped",
    source,
    () => source.text,
    () => 0,
  );
  source.text = "words";
  dropKept("draft", "dropped");
  flushKept();
  assert.equal(kept.entries.size, 0);
});
