import { test } from "node:test";
import assert from "node:assert/strict";
import { createEffortCommit } from "./effort-commit.ts";

const turn = () => new Promise(done => setTimeout(done, 0));

/** A client in `state`, whose server answers each request when the test says so. */
function harness(state = "low", wait = 1000) {
  const requests = [],
    failures = [],
    done = [];
  const client = { state };
  const commit = createEffortCommit({
    send: stop => new Promise((accept, refuse) => requests.push({ stop, accept, refuse })),
    current: () => client.state,
    done: stop => done.push(stop),
    failed: cause => failures.push(cause),
    wait,
  });
  return {
    commit,
    requests,
    failures,
    done,
    /** What the slider shows. */
    shown: () => commit.wanted.value ?? client.state,
    async reports(stop) {
      client.state = stop;
      commit.changed();
      await turn();
    },
  };
}

test("the chosen depth stays shown from the release until the client runs at it", async () => {
  const h = harness("low");
  h.commit.pick("high");
  assert.equal(h.shown(), "high");
  h.requests[0].accept();
  await turn();
  assert.equal(h.shown(), "high", "taken by the server is not yet in effect");
  await h.reports("high");
  assert.equal(h.commit.wanted.value, undefined);
  assert.equal(h.shown(), "high");
  assert.deepEqual(h.done, ["high"]);
  assert.deepEqual(h.failures, []);
});

test("the default is sent like any other stop, and confirmed by the client", async () => {
  const h = harness("high");
  h.commit.pick("");
  assert.deepEqual(
    h.requests.map(request => request.stop),
    [""],
  );
  h.requests[0].accept();
  await turn();
  assert.equal(h.shown(), "");
  await h.reports("");
  assert.deepEqual([h.shown(), h.commit.wanted.value, h.done], ["", undefined, [""]]);
});

test("a refused depth falls back to the one in effect, with the reason", async () => {
  const h = harness("low");
  h.commit.pick("high");
  h.requests[0].refuse(new Error("Session is not running"));
  await turn();
  assert.equal(h.shown(), "low");
  assert.equal(h.failures[0].message, "Session is not running");
  // The client's own refusal comes after the server took it.
  h.commit.pick("max");
  h.requests[1].accept();
  await turn();
  h.commit.refused("max is not offered");
  await turn();
  assert.equal(h.shown(), "low");
  assert.equal(h.failures[1], "max is not offered");
  assert.deepEqual(h.done, []);
});

test("a client that never answers does not hold the thumb for ever", async () => {
  const h = harness("low", 20);
  h.commit.pick("high");
  h.requests[0].accept();
  await new Promise(done => setTimeout(done, 40));
  assert.equal(h.shown(), "low");
  assert.deepEqual(h.failures, [undefined]);
});

test("the newest choice wins: one request at a time, and late answers are not shown", async () => {
  const h = harness("low");
  h.commit.pick("medium");
  h.commit.pick("high");
  h.commit.pick("max");
  assert.equal(h.requests.length, 1, "the rest wait for the first answer");
  h.requests[0].accept();
  await turn();
  await h.reports("medium");
  assert.equal(h.shown(), "max", "the older answer must not take the thumb back");
  assert.deepEqual(
    h.requests.map(request => request.stop),
    ["medium", "max"],
    "what was passed over is never sent",
  );
  h.requests[1].accept();
  await turn();
  await h.reports("max");
  assert.deepEqual([h.shown(), h.commit.wanted.value, h.done], ["max", undefined, ["max"]]);
});

test("the refusal of an older choice is not the newer one's", async () => {
  const h = harness("low");
  h.commit.pick("max");
  h.commit.pick("high");
  h.requests[0].accept();
  await turn();
  h.commit.refused("max is not offered");
  await turn();
  assert.equal(h.shown(), "high");
  assert.deepEqual(h.failures, []);
  h.requests[1].accept();
  await turn();
  await h.reports("high");
  assert.deepEqual(h.done, ["high"]);
});

test("a message waits for the depth, and another session does not inherit it", async () => {
  const h = harness("low");
  await h.commit.settled();
  let sent = false;
  h.commit.pick("high");
  void h.commit.settled().then(() => (sent = true));
  await turn();
  assert.equal(sent, false);
  h.requests[0].accept();
  await turn();
  await h.reports("high");
  assert.equal(sent, true);
  h.commit.pick("low");
  h.commit.reset();
  h.requests[1].refuse(new Error("late"));
  await turn();
  assert.deepEqual([h.commit.wanted.value, h.failures], [undefined, []]);
});

test("choosing the depth already in effect asks for nothing", () => {
  const h = harness("low");
  h.commit.pick("low");
  assert.deepEqual([h.requests.length, h.commit.wanted.value], [0, undefined]);
});
