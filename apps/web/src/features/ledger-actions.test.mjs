import assert from "node:assert/strict";
import test from "node:test";
import { effectScope, shallowRef } from "vue";
import { ANSWER_WAIT, conditionKey, createLedgerActions, LOOK_WAIT } from "./ledger-actions.ts";

const ticket = (id, stage = "review") => ({ id, stage });
const view = (id, tickets, extra = {}) => ({ requirement: { id }, tickets, ...extra });
const deferred = () => {
  let resolve, reject;
  const promise = new Promise((yes, no) => ([resolve, reject] = [yes, no]));
  return { promise, resolve, reject };
};
function ledger(list, full = {}) {
  const views = shallowRef(list);
  const fullViews = shallowRef(full);
  const calls = { invalidate: 0, refresh: 0 };
  const actions = createLedgerActions({
    views,
    fullViews,
    invalidate: () => calls.invalidate++,
    refresh: async () => void calls.refresh++,
  });
  const stage = id => views.value.flatMap(item => item.tickets).find(item => item.id === id)?.stage;
  return { views, fullViews, calls, stage, ...actions };
}
const accept = (id, requirementId = "r") => ({ id, requirementId, kind: "accept" });

test("a ticket is pending at once and keeps its stage until the server answers", async () => {
  const book = ledger([view("r", [ticket("a"), ticket("b")])]);
  const answer = deferred();
  const done = book.run(accept("a"), () => answer.promise);
  assert.equal(book.pending.value.get("a"), "accept");
  assert.equal(book.pending.value.has("b"), false, "another ticket is not held");
  assert.equal(book.stage("a"), "review", "nothing is claimed before the answer");
  answer.resolve(view("r", [ticket("a", "delivered"), ticket("b")]));
  await done;
  assert.equal(book.stage("a"), "delivered");
  assert.equal(book.pending.value.size, 0);
  assert.deepEqual(book.calls, { invalidate: 1, refresh: 1 });
});

test("a second click on the same ticket sends nothing", async () => {
  const book = ledger([view("r", [ticket("a")])]);
  const answer = deferred();
  let sent = 0;
  const send = () => (sent++, answer.promise);
  const first = book.run(accept("a"), send);
  assert.equal(await book.run(accept("a"), send), undefined);
  assert.equal(await book.run({ ...accept("a"), kind: "settle" }, send), undefined);
  assert.equal(sent, 1);
  answer.resolve(view("r", [ticket("a", "delivered")]));
  await first;
});

test("a refusal is thrown and leaves the ticket as it was, ready to be tried again", async () => {
  const book = ledger([view("r", [ticket("a")])]);
  const before = book.views.value;
  await assert.rejects(
    book.run(accept("a"), async () => {
      throw Error("The ready report changed");
    }),
    /report changed/,
  );
  assert.equal(book.views.value, before);
  assert.equal(book.pending.value.size, 0);
  assert.equal(book.calls.refresh, 1, "the list is read again: the refusal says it was out of date");
  await book.run(accept("a"), async () => view("r", [ticket("a", "delivered")]));
  assert.equal(book.stage("a"), "delivered");
});

test("crossing answers about one requirement do not undo each other, whichever comes last", async () => {
  for (const order of [
    ["a", "b"],
    ["b", "a"],
  ]) {
    const book = ledger([view("r", [ticket("a"), ticket("b")])]);
    const answers = { a: deferred(), b: deferred() };
    const done = {
      a: book.run(accept("a"), () => answers.a.promise),
      b: book.run(accept("b"), () => answers.b.promise),
    };
    // Each was written before the other's change.
    const written = {
      a: view("r", [ticket("a", "delivered"), ticket("b")]),
      b: view("r", [ticket("a"), ticket("b", "delivered")]),
    };
    for (const id of order) {
      answers[id].resolve(written[id]);
      await done[id];
      assert.equal(book.calls.refresh, id === order[0] ? 0 : 1, "one read, after the last");
    }
    assert.deepEqual([book.stage("a"), book.stage("b")], ["delivered", "delivered"]);
  }
});

test("without a crossing the whole requirement is taken, with what the change unblocked", async () => {
  const book = ledger([view("r", [ticket("a"), ticket("b", "blocked")]), view("other", [ticket("c")])]);
  const other = book.views.value[1];
  await book.run(accept("a"), async () => view("r", [ticket("a", "delivered"), ticket("b", "queued")]));
  assert.equal(book.stage("b"), "queued");
  assert.equal(book.views.value[1], other, "other requirements keep their objects");
});

test("an open page's full copy is replaced with the list, which stays a brief one", async () => {
  const stale = view("r", [ticket("a")]);
  const book = ledger([view("r", [ticket("a")], { brief: true })], { r: stale });
  const answer = view("r", [ticket("a", "delivered")]);
  await book.run(accept("a"), async () => answer);
  assert.equal(book.fullViews.value.r, answer);
  assert.equal(book.views.value[0].brief, true);
  assert.equal(book.stage("a"), "delivered");
});

test("an answer for a super agent no longer shown changes nothing", async () => {
  const book = ledger([view("r", [ticket("a")])]);
  const answer = deferred();
  const done = book.run(accept("a"), () => answer.promise);
  book.views.value = [];
  answer.resolve(view("r", [ticket("a", "delivered")]));
  await done;
  assert.deepEqual(book.views.value, []);
  assert.deepEqual(book.fullViews.value, {});
});

test("an emergency release crossing an acceptance takes only the tickets it released", async () => {
  const book = ledger([view("r", [ticket("a"), ticket("b"), ticket("c")])]);
  const accepted = deferred(),
    released = deferred();
  const first = book.run(accept("a"), () => accepted.promise);
  const second = book.run({ id: "r", requirementId: "r", kind: "accept", tickets: ["b"] }, () => released.promise);
  accepted.resolve(view("r", [ticket("a", "delivered"), ticket("b"), ticket("c")]));
  await first;
  released.resolve(view("r", [ticket("a"), ticket("b", "delivered"), ticket("c")]));
  await second;
  assert.deepEqual([book.stage("a"), book.stage("b")], ["delivered", "delivered"]);
});

test("an answer older than a list read since takes only its own ticket", async () => {
  const book = ledger([view("r", [ticket("a"), ticket("b", "failed")])]);
  const answer = deferred();
  const done = book.run(accept("a"), () => answer.promise);
  // B was restarted meanwhile, and the list read after it.
  book.views.value = [view("r", [ticket("a"), ticket("b", "running")])];
  book.listed();
  answer.resolve(view("r", [ticket("a", "delivered"), ticket("b", "failed")]));
  await done;
  assert.deepEqual([book.stage("a"), book.stage("b")], ["delivered", "running"]);
});

test("a slow request does not keep the list from being read, once for those that end together", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const book = ledger([view("r", [ticket("a"), ticket("b"), ticket("c")])]);
  const slow = deferred();
  const last = book.run(accept("a"), () => slow.promise);
  await Promise.all(["b", "c"].map(id => book.run(accept(id), async () => view("r", [ticket(id, "delivered")]))));
  assert.equal(book.calls.refresh, 0);
  t.mock.timers.tick(1000);
  assert.equal(book.calls.refresh, 1);
  slow.resolve(view("r", [ticket("a", "delivered")]));
  await last;
  assert.equal(book.calls.refresh, 2);
  t.mock.timers.tick(1000);
  assert.equal(book.calls.refresh, 2, "nothing is left to read");
});

test("an answer for a super agent no longer shown leaves the reads of this one alone", async () => {
  const book = ledger([]);
  await book.run(accept("a"), async () => view("r", [ticket("a", "delivered")]));
  assert.equal(book.calls.invalidate, 0);
});

test("nothing is read again once the pane is gone", async () => {
  const scope = effectScope();
  const book = scope.run(() => ledger([view("r", [ticket("a"), ticket("b")])]));
  const [one, two] = [deferred(), deferred()];
  const first = book.run(accept("a"), () => one.promise);
  const second = book.run(accept("b"), () => two.promise);
  one.resolve(view("r", [ticket("a", "delivered"), ticket("b")]));
  await first; // Its read now waits for the other.
  scope.stop();
  await new Promise(done => setTimeout(done, 350));
  two.resolve(view("r", [ticket("a", "delivered"), ticket("b", "delivered")]));
  await second;
  assert.equal(book.calls.refresh, 0);
});

// What follows is about answers that do not come.
const waiting = () => new Promise(() => {});
const flush = async () => {
  for (let i = 0; i < 10; i++) await Promise.resolve();
};
/** Accepting "a", with `read` answering how things stand; time moves by hand. */
function unanswered(t, read, extra = {}) {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const views = shallowRef([view("r", [ticket("a"), ticket("b")])]);
  const reads = [];
  const book = createLedgerActions({
    views,
    fullViews: shallowRef({}),
    invalidate() {},
    refresh: async () => {},
    read: id => (reads.push(id), read()),
  });
  const delivered = now => now.tickets.find(item => item.id === "a").stage === "delivered";
  const target = { ...accept("a"), done: delivered, repeatable: true, ...extra };
  const stage = id => views.value[0].tickets.find(item => item.id === id).stage;
  return { ...book, views, reads, target, stage, wait: () => book.waits.value.get("a")?.state };
}
const still = view("r", [ticket("a"), ticket("b")]);
const over = view("r", [ticket("a", "delivered"), ticket("b")]);

test("an answer that got lost is found by asking how things stand, without sending again", async t => {
  const book = unanswered(t, async () => over);
  let sent = 0;
  const done = book.run(book.target, () => (sent++, waiting()));
  t.mock.timers.tick(ANSWER_WAIT - 1);
  assert.deepEqual([book.reads.length, book.wait()], [0, undefined], "not asked early");
  t.mock.timers.tick(1);
  assert.equal(book.wait(), "checking");
  await done;
  assert.equal(book.stage("a"), "delivered");
  assert.deepEqual([sent, book.pending.value.size, book.waits.value.size], [1, 0, 0]);
});

test("one that has not happened is said so, stays held, and is sent again only when asked to", async t => {
  const book = unanswered(t, async () => still);
  const answers = [deferred(), deferred()];
  let sent = 0;
  const done = book.run(book.target, () => answers[sent++].promise);
  t.mock.timers.tick(ANSWER_WAIT);
  await flush();
  assert.deepEqual([book.wait(), sent], ["not_done", 1]);
  assert.equal(book.pending.value.get("a"), "accept", "a plain click still sends nothing");
  assert.equal(book.pending.value.has("b"), false);
  book.resend("a");
  assert.deepEqual([book.wait(), sent], [undefined, 2]);
  answers[1].resolve(over);
  await done;
  assert.equal(book.stage("a"), "delivered");
  answers[0].reject(Error("too late"));
  await flush();
  assert.deepEqual([book.stage("a"), book.pending.value.size], ["delivered", 0]);
});

test("what cannot be told is not guessed: unread, or an action the ledger does not show", async t => {
  const failing = unanswered(t, async () => {
    throw Error("down");
  });
  void failing.run(failing.target, waiting);
  t.mock.timers.tick(ANSWER_WAIT);
  await flush();
  assert.equal(failing.wait(), "unread");
  t.mock.timers.reset();

  const silent = unanswered(t, waiting);
  void silent.run(silent.target, waiting);
  t.mock.timers.tick(ANSWER_WAIT);
  t.mock.timers.tick(LOOK_WAIT);
  await flush();
  assert.equal(silent.wait(), "unread", "the question has an end of its own");
  t.mock.timers.reset();

  const traceless = unanswered(t, async () => over, { done: undefined, repeatable: false, kind: "send" });
  let sent = 0;
  void traceless.run(traceless.target, () => (sent++, waiting()));
  t.mock.timers.tick(ANSWER_WAIT);
  await flush();
  assert.equal(traceless.wait(), "unknown");
  traceless.resend("a");
  assert.equal(sent, 1, "one that is not harmless twice is never sent again");
});

test("looking again finds what happened since", async t => {
  let now = still;
  const book = unanswered(t, async () => now);
  const done = book.run(book.target, waiting);
  t.mock.timers.tick(ANSWER_WAIT);
  await flush();
  assert.equal(book.wait(), "not_done");
  now = over;
  book.look("a");
  await done;
  assert.deepEqual([book.stage("a"), book.pending.value.size], ["delivered", 0]);
});

test("a list that shows an unanswered one done ends it", async t => {
  const book = unanswered(t, async () => still);
  const done = book.run(book.target, waiting);
  book.views.value = [over];
  book.listed();
  assert.equal(book.pending.value.size, 1, "within its time the answer is waited for");
  t.mock.timers.tick(ANSWER_WAIT);
  await flush();
  book.listed();
  await done;
  assert.deepEqual([book.pending.value.size, book.waits.value.size], [0, 0]);
});

test("a refusal after a second sending, or a line cut, is checked before it is told", async t => {
  const done = unanswered(t, async () => over);
  await done.run(done.target, async () => {
    throw Object.assign(Error("connection lost"), { outcomeUnknown: true });
  });
  assert.equal(done.stage("a"), "delivered", "the first one had gone through");
  t.mock.timers.reset();

  const refused = unanswered(t, async () => still);
  await assert.rejects(
    refused.run(refused.target, async () => {
      throw Object.assign(Error("connection lost"), { outcomeUnknown: true });
    }),
    /connection lost/,
  );
  assert.deepEqual([refused.stage("a"), refused.pending.value.size], ["review", 0]);
});

test("one let go holds nothing, its late refusal is still told, and a newer one's hold is its own", async t => {
  const book = unanswered(t, async () => still);
  const answers = [deferred(), deferred()];
  const first = book.run(book.target, () => answers[0].promise);
  t.mock.timers.tick(ANSWER_WAIT);
  await flush();
  book.release("a");
  assert.deepEqual([book.pending.value.size, book.waits.value.size], [0, 0]);
  const second = book.run(book.target, () => answers[1].promise);
  answers[0].reject(Error("refused late"));
  assert.equal(await first, undefined, "a newer one has taken its place");
  assert.equal(book.pending.value.get("a"), "accept");
  book.release();
  assert.equal(book.pending.value.size, 0);
  answers[1].reject(Error("refused"));
  await assert.rejects(second, /refused/);
});

test("two conditions of one requirement are held apart, and their crossing answers both stay", async () => {
  const wanted = (one, two) => ({
    requirement: { id: "r", acceptance: [{ met: one }, { met: two }] },
    tickets: [ticket("a")],
  });
  const book = ledger([wanted(false, false)]);
  const tick = index => ({ id: conditionKey("r", index), requirementId: "r", kind: "check", condition: index });
  const [one, two] = [deferred(), deferred()];
  const first = book.run(tick(0), () => one.promise);
  assert.deepEqual([...book.pending.value.keys()], ["r#0"], "neither the requirement nor its tickets are held");
  const second = book.run(tick(1), () => two.promise);
  two.resolve(wanted(false, true));
  await second;
  one.resolve(wanted(true, false));
  await first;
  assert.deepEqual(
    book.views.value[0].requirement.acceptance.map(item => item.met),
    [true, true],
  );
});
