import assert from "node:assert/strict";
import test from "node:test";
import { effectScope, shallowRef } from "vue";
import { createLedgerActions } from "./ledger-actions.ts";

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
