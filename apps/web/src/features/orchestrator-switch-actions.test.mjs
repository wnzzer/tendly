// The pane is reused when another super agent is opened in it, so an action
// sent for the first one can be answered while the second is shown. This runs
// the pane's own setup, without its template: what it would show is its state.
import assert from "node:assert/strict";
import { after, afterEach, before, test } from "node:test";
import { createRenderer, h, nextTick, shallowReactive, ssrContextKey } from "vue";
import { openApp } from "../compiled-app.mjs";

const realFetch = globalThis.fetch;
let compiled, Pane, app;
before(async () => {
  compiled = await openApp();
  Pane = { ...(await compiled.load("features/OrchestratorPane.vue")).default, render: () => null };
  // Hidden, so the pane's own poll stays out of what each test does.
  globalThis.document = {
    visibilityState: "hidden",
    documentElement: {},
    addEventListener() {},
    removeEventListener() {},
  };
});
afterEach(() => app?.unmount());
after(async () => {
  globalThis.fetch = realFetch;
  delete globalThis.document;
  await compiled?.close();
});

const at = "2026-12-23T00:00:00Z";
const ticket = (id, extra = {}) => ({
  id,
  key: id.toUpperCase(),
  title: id,
  requirement_id: `r-${id[0]}`,
  workspace_id: "w",
  stage: "review",
  activity: "idle",
  provider: "codex",
  depends_on: [],
  depends_on_keys: [],
  acceptance: [],
  settle: { action: "settle" },
  created_at: at,
  updated_at: at,
  last_report: { id: 1, state: "ready", summary: "Done", created_at: at },
  ...extra,
});
const view = (id, tickets) => ({
  requirement: { id, title: id, goal: "", status: "active", acceptance: [], created_at: at, updated_at: at },
  tickets,
  progress: { tickets: tickets.length },
});
const settled = async () => {
  for (let i = 0; i < 5; i++) await new Promise(done => setImmediate(done));
};

/** The pane on super agent A, with every change it sends held until `answer` or `refuse`. */
async function openPane() {
  const ledgers = { A: [view("r-a", [ticket("a1"), ticket("a2")])], B: [view("r-b", [ticket("b1")])] };
  const none = () => null;
  const held = [];
  const json = (body, status = 200) =>
    new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
  globalThis.fetch = (input, init = {}) => {
    const url = new URL(String(input), "http://localhost");
    if ((init.method ?? "GET") !== "GET")
      return new Promise(done =>
        held.push({
          path: url.pathname,
          body: init.body && JSON.parse(init.body),
          answer: body => done(json(body)),
          refuse: message => done(json({ error: message }, 409)),
        }),
      );
    const brain = url.searchParams.get("brain_session_id");
    if (url.pathname === "/api/orchestrator/requirements" && !ledgers[brain]) return new Promise(none);
    if (url.pathname === "/api/orchestrator/requirements")
      return Promise.resolve(json({ requirements: ledgers[brain] }));
    return Promise.resolve(json({}, 404));
  };
  const props = shallowReactive({ paneId: "p", brainSessionId: "A", workspaces: [], sessions: [], profiles: [] });
  const { createApp } = createRenderer({
    createComment: () => ({}),
    createElement: () => ({}),
    createText: () => ({}),
    insert: none,
    remove: none,
    patchProp: none,
    setText: none,
    setElementText: none,
    parentNode: none,
    nextSibling: none,
  });
  let pane;
  app = createApp({ render: () => h(Pane, { ...props, ref: value => (pane = value ?? pane) }) });
  // Built for the server, its setup notes there which module it is.
  app.provide(ssrContextKey, {});
  app.config.warnHandler = none;
  app.mount({});
  const state = pane.$.setupState;
  const show = async brain => {
    props.brainSessionId = brain;
    await nextTick();
    await settled();
  };
  await settled();
  assert.equal(state.views[0].requirement.id, "r-a", "the ledger of A is read");
  return { state, held, ledgers, show, shown: id => state.views[0].tickets.find(item => item.id === id) };
}

test("a refusal shows with its ticket while its super agent is the one shown", async () => {
  const { state, held, shown } = await openPane();
  void state.handleAccept(shown("a1"));
  held[0].refuse("The ready report changed");
  await settled();
  assert.deepEqual(state.actionErrorLines, [
    { id: "a1", text: "「验收」没有完成：The ready report changed", name: "A1" },
  ]);
  assert.equal(state.pending.size, 0);
});

for (const [name, send] of [
  ["accepting", (state, item) => state.handleAccept(item)],
  ["settling", (state, item) => state.handleSettle(item, true)],
  ["ticking a condition", (state, item) => state.toggleCondition({ ticket: item, index: 0 }, true)],
  ["ticking a requirement's condition", state => state.toggleCondition({ requirementId: "r-a", index: 0 }, true)],
  ["approving", state => state.approvePlan("r-a")],
  ["ending a review", (state, item) => state.endTicketReviews([item])],
])
  test(`${name}, refused after another super agent is shown, says nothing there`, async () => {
    const { state, held, show, shown } = await openPane();
    void send(state, shown("a1"));
    assert.equal(held.length, 1);
    await show("B");
    held[0].refuse("The ready report changed");
    // The refusal alone: a later read of the ledger clears `loadError` by itself.
    await settled();
    assert.deepEqual(state.actionErrorLines, []);
    assert.equal(state.loadError, "");
    assert.equal(state.pending.size, 0, "the hold is let go");
    assert.equal(state.views[0].requirement.id, "r-b");
  });

test("a speed nobody chose is left out, and the answer that it was dropped is shown", async () => {
  const { toasts } = await compiled.load("features/toasts.ts");
  toasts.splice(0);
  const { state, held, shown } = await openPane();
  const to = { provider: "codex", endpointId: "e", model: "", effort: "" };
  const note =
    "Fast was turned off: tickets on a paired machine do not support Fast yet. The ticket now uses Standard.";
  void state.sendOutAnew(shown("a1"), to, "m");
  assert.ok(!("codex_fast" in held[0].body));
  held[0].answer({ ...view("r-a", [ticket("a1"), ticket("a2")]), codex_fast_note: note });
  await settled();
  assert.deepEqual(
    toasts.map(({ message, tone }) => [message, tone]),
    [["配对机器上的工单暂不支持 Fast，已切回 Standard。", "warn"]],
  );
  toasts.splice(0);
  void state.sendOutAnew(shown("a2"), to, "m");
  held[1].answer(view("r-a", [ticket("a1"), ticket("a2")]));
  await settled();
  assert.equal(toasts.length, 0);
});

test("reviews ended for another super agent leave no line in this one", async () => {
  const { state, held, show, shown } = await openPane();
  void state.endTicketReviews([shown("a1")]);
  await show("B");
  held[0].answer({ ended: [{ ticket_id: "a1", key: "A1" }], skipped: [] });
  await settled();
  assert.equal(state.endedLine, "");
  assert.equal(state.pending.size, 0);
});

test("an acceptance that did not deliver opens its ticket only if the pane never left", async () => {
  for (const path of [[], ["B"], ["B", "A"]]) {
    const { state, held, show, shown } = await openPane();
    void state.handleAccept(shown("a1"));
    for (const brain of path) await show(brain);
    held[0].answer(view("r-a", [ticket("a1"), ticket("a2")]));
    await settled();
    assert.equal(state.ticketDetailId, path.length ? "" : "a1", `by way of ${path.join(", ") || "nowhere"}`);
    if (path.at(-1) === "B") assert.equal(state.acceptBlocked, null);
    await show("A");
    assert.equal(state.ticketDetail?.id, path.length ? undefined : "a1");
    assert.equal(state.pending.size, 0);
    app.unmount();
  }
});

test("a refusal that comes once its super agent is shown again is still told", async () => {
  const { state, held, show, shown } = await openPane();
  void state.handleAccept(shown("a1"));
  await show("B");
  await show("A");
  held[0].refuse("The ready report changed");
  await settled();
  assert.deepEqual(
    state.actionErrorLines.map(line => line.name),
    ["A1"],
  );
});

test("a risk dialog opened for another super agent's ticket is not closed by the earlier answer", async () => {
  const { state, held, show, shown } = await openPane();
  state.openRiskAction({ kind: "force", ticket: shown("a1") });
  void state.submitRiskAction("Checked by hand");
  await show("B");
  state.openRiskAction({ kind: "force", ticket: shown("b1") });
  held[0].answer(view("r-a", [ticket("a1", { stage: "delivered" }), ticket("a2")]));
  await settled();
  assert.equal(state.riskAction?.ticket.id, "b1");
  assert.equal(state.pending.size, 0);
});

test("a ticket being accepted is held in the batch bar and in the questions about it, and no other is", async () => {
  const { state, held, shown } = await openPane();
  void state.handleAccept(shown("a1"));
  state.confirming = { kind: "ticket", ticket: shown("a2") };
  assert.equal(state.confirmLocked, false);
  state.confirming = { kind: "ticket", ticket: shown("a1") };
  assert.equal(state.confirmLocked, true);
  state.confirming = { kind: "requirement", view: state.views[0] };
  assert.equal(state.confirmLocked, true, "cancelling the requirement would cancel it too");
  void state.confirmed();
  assert.equal(held.length, 1, "nothing is sent");
  held[0].refuse("No");
  await settled();
  assert.equal(state.confirmLocked, false);
});

test("an acceptance answered from before another ticket's retry does not undo it on screen", async () => {
  const { state, held, ledgers, shown } = await openPane();
  void state.handleAccept(shown("a1"));
  state.perform(shown("a2"), "retry", "drawer");
  assert.equal(held.length, 2);
  ledgers.A = [view("r-a", [ticket("a1"), ticket("a2", { stage: "running" })])];
  held[1].answer(ledgers.A[0]);
  await settled();
  assert.equal(shown("a2").stage, "running");
  ledgers.A = undefined; // The read behind the answer is slow: what shows is the answer's own.
  held[0].answer(view("r-a", [ticket("a1", { stage: "delivered" }), ticket("a2")]));
  await settled();
  assert.deepEqual([shown("a1").stage, shown("a2").stage], ["delivered", "running"]);
});

for (const [name, send] of [
  ["restarting a ticket", (state, item) => state.restartTicketNow(item)],
  ["saving its endpoint", state => state.saveTicketConfiguration({ endpoint_id: "e" })],
])
  for (const end of ["answer", "refuse"])
    test(`${name} leaves the page open for another super agent alone, on ${end}`, async () => {
      const { state, held, show, shown } = await openPane();
      state.showTicket("a1");
      void send(state, shown("a1"));
      assert.equal(held.length, 1);
      await show("B");
      state.showTicket("b1");
      held[0][end](end === "answer" ? view("r-a", [ticket("a1")]) : "The worker is still running");
      await settled();
      assert.equal(state.ticketDetailId, "b1");
      assert.equal(state.ticketDetailError, "");
      assert.equal(state.pending.size, 0);
    });

for (const [name, send] of [
  ["a message", (state, item) => state.sendInline(item, "Go on", "drawer")],
  ["an interrupt", (state, item) => state.interrupt(item)],
  [
    "a batch",
    (state, item) => {
      state.pick(item, true);
      state.batchText = "Go on";
      return state.batch("send");
    },
  ],
])
  test(`${name} refused after another super agent is shown says nothing there`, async () => {
    const running = { stage: "running", activity: "working", session_id: "s-a1" };
    const { state, held, ledgers, show, shown } = await openPane();
    ledgers.A = [view("r-a", [ticket("a1", running), ticket("a2")])];
    await show("B");
    await show("A");
    void send(state, shown("a1"));
    await settled();
    assert.equal(held.length, 1);
    await show("B");
    state.inline = { place: "drawer", ticketId: "b1", kind: "message" };
    held[0].refuse("The session is gone");
    await settled();
    assert.equal(state.inline?.ticketId, "b1");
    assert.equal(state.inlineError, "");
    assert.deepEqual(state.batchOutcome, []);
    assert.equal(state.pending.size, 0);
  });

test("what was open or said for one super agent goes when another is shown", async () => {
  const { state, show, shown } = await openPane();
  state.showTicket("a1");
  state.openRiskAction({ kind: "force", ticket: shown("a1") });
  state.confirming = { kind: "ticket", ticket: shown("a1") };
  state.endedLine = "Review ended for A1";
  state.showBatchOutcome([{ ticket: shown("a1"), call: "send" }]);
  await show("B");
  assert.equal(state.ticketDetailId, "");
  assert.equal(state.riskAction, undefined);
  assert.equal(state.confirming, undefined);
  assert.equal(state.endedLine, "");
  assert.deepEqual(state.batchOutcome, []);
});

test("token sums stay as last read when they cannot be read again", async () => {
  const { state } = await openPane();
  const read = globalThis.fetch;
  let failed = 0;
  state.ticketTokens = { a1: { total: 1 } };
  globalThis.fetch = (input, init) => {
    if (!String(input).includes("/usage?")) return read(input, init);
    failed++;
    return Promise.resolve(new Response("{}", { status: 500 }));
  };
  state.tokensAt = 0;
  await state.refresh();
  await settled();
  assert.equal(failed, 1);
  assert.deepEqual(state.ticketTokens, { a1: { total: 1 } });
});

test("the picked reviews can be ended while one of them already is, and are held once all are", async () => {
  const { state, held, ledgers, show, shown } = await openPane();
  const reviewed = { stage: "delivered", settle: { action: "end_review" } };
  ledgers.A = [view("r-a", [ticket("a1", reviewed), ticket("a2", reviewed)])];
  await show("B");
  await show("A");
  state.pick(shown("a1"), true);
  state.pick(shown("a2"), true);
  assert.equal(state.pickedReviews.length, 2);
  void state.endTicketReviews([shown("a1")]);
  assert.equal(state.endReviewLocked, false);
  void state.endTicketReviews(state.pickedReviews);
  assert.equal(held.length, 2);
  assert.equal(state.endReviewLocked, true);
});

test("a requirement's condition on its way holds no ticket, and an acceptance no other condition", async () => {
  const { state, held, shown } = await openPane();
  void state.toggleCondition({ requirementId: "r-a", index: 0 }, true);
  assert.deepEqual([...state.pending.keys()], ["r-a#0"]);
  assert.equal(state.locked("a1"), false);
  void state.handleAccept(shown("a1"));
  void state.handleAccept(shown("a2"));
  void state.toggleCondition({ requirementId: "r-a", index: 1 }, true);
  assert.deepEqual(
    held.map(item => item.path.replace("/api/orchestrator/", "")),
    ["requirements/r-a/acceptance/0", "tickets/a1/accept", "tickets/a2/accept", "requirements/r-a/acceptance/1"],
  );
  held[1].answer(view("r-a", [ticket("a1", { stage: "delivered" }), ticket("a2")]));
  await settled();
  assert.deepEqual([...state.pending.keys()].sort(), ["a2", "r-a#0", "r-a#1"]);
});

test("holds go when another super agent is shown, and none is left on the way back", async () => {
  const { state, held, show, shown } = await openPane();
  void state.toggleCondition({ requirementId: "r-a", index: 0 }, true);
  void state.handleAccept(shown("a1"));
  await show("B");
  assert.equal(state.pending.size, 0);
  assert.equal(state.locked("b1"), false);
  await show("A");
  assert.deepEqual([state.pending.size, state.locked("a1")], [0, false]);
  void state.handleAccept(shown("a1"));
  assert.equal(held.length, 3, "it can be asked again");
});
