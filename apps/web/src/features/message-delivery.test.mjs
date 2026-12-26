import { test } from "node:test";
import assert from "node:assert/strict";
import { ApiConnectionError, ApiError } from "./api.ts";
import { acknowledgeDraft, restoreSent, takeSent } from "./chat-model.ts";
import {
  after,
  cannotBeAsked,
  deliveryUncertain,
  forgetFailed,
  outgoingMessages,
  parseFound,
  pendingMessage,
  putInComposer,
  refuseSent,
  refusedAsMoved,
  settleAccepted,
  settleFailed,
  settleFound,
  stageOf,
  step,
  turnStillGoing,
  uncertainMessages,
  unsettledMessages,
  withOutgoing,
  wordsOf,
} from "./message-delivery.ts";

const session = { endpoint_profile_id: "work", configuration_revision: 3 };
const sending = (text = "hello") => ({ text, pending: pendingMessage("m1", text.trim(), text, session) });

test("a pending message remembers the endpoint and configuration it was sent under", () => {
  assert.deepEqual(pendingMessage("m1", "hi", " hi", session), {
    id: "m1",
    content: "hi",
    text: " hi",
    state: "sending",
    profileId: "work",
    configurationRevision: 3,
  });
  assert.equal(pendingMessage("m1", "hi", "hi", { endpoint_profile_id: null }).configurationRevision, 0);
});

test("only a refusal is known not to have arrived", () => {
  assert.equal(deliveryUncertain(new ApiError("Bad request", 400)), false);
  assert.equal(deliveryUncertain(new ApiError("Conflict", 409)), false);
  assert.equal(deliveryUncertain(new ApiError("Server error", 500)), true);
  assert.equal(deliveryUncertain(new ApiError("Redirect", 302)), true);
  assert.equal(deliveryUncertain(new ApiConnectionError("POST")), true);
  assert.equal(deliveryUncertain(new Error("no status")), true);
  assert.equal(deliveryUncertain("thrown string"), true);
});

test("an accepted message leaves the composer, and its own receipt clears it", () => {
  const draft = sending();
  settleAccepted(draft, "m1", "hello", { accepted: true, id: "m1" });
  assert.equal(draft.text, "");
  assert.equal(draft.pending, undefined);
  assert.equal(draft.notice, undefined);
});

test("a receipt for another message leaves this one waiting for its event", () => {
  const draft = sending();
  settleAccepted(draft, "m1", "hello", { accepted: true, id: "older" });
  assert.equal(draft.text, "");
  assert.equal(draft.pending.state, "unknown");
  assert.match(draft.notice, /Message accepted/);
});

test("text typed after sending is kept when the send is accepted", () => {
  const draft = sending();
  draft.text = "next thought";
  settleAccepted(draft, "m1", "hello", { accepted: true, id: "m1" });
  assert.equal(draft.text, "next thought");
});

test("a refused message goes back into an empty composer", () => {
  const draft = sending();
  draft.text = "";
  settleFailed(draft, "m1", "hello", new ApiError("Bad request", 400));
  assert.equal(draft.pending, undefined);
  assert.equal(draft.text, "hello");
  const typed = sending();
  typed.text = "newer";
  settleFailed(typed, "m1", "hello", new ApiError("Bad request", 400));
  assert.equal(typed.text, "newer");
});

test("a message that may have arrived stays pending and is not resent", () => {
  const draft = sending();
  settleFailed(draft, "m1", "hello", new ApiConnectionError("POST"));
  assert.equal(draft.pending.state, "unknown");
  assert.match(draft.notice, /may have been sent/);
});

test("a failure for a message already replaced changes nothing", () => {
  const draft = sending();
  settleFailed(draft, "other", "hello", new ApiError("Bad request", 400));
  assert.equal(draft.pending.id, "m1");
  assert.equal(draft.pending.state, "sending");
});

/** Sent from the pane: the composer is empty and open while the message is on its way. */
const taken = (text = "hello", more = {}) => {
  const draft = { ...sending(text), ...more };
  takeSent(draft);
  return draft;
};
const ticket = { kind: "ticket", id: "t1" },
  other = { kind: "ticket", id: "t2" };
const file = { path: ".tendly-files/a.png", name: "a.png", bytes: 1 };
const refused = new ApiError("Bad request", 400);

test("sending empties the composer, and what is typed meanwhile survives the acceptance", () => {
  const draft = taken("hello", { references: [{ offset: 5, ref: ticket }], attachments: [file] });
  assert.equal(draft.text, "");
  assert.equal(draft.references, undefined);
  assert.deepEqual(draft.attachments, []);
  // Even the very same words: they are a message of their own.
  draft.text = "hello";
  settleAccepted(draft, "m1", "hello", { accepted: true, id: "m1" });
  assert.equal(draft.text, "hello");
  assert.equal(draft.pending, undefined);
  const streamed = taken();
  streamed.text = "hello";
  acknowledgeDraft(streamed, [{ type: "message", id: "m1", role: "user", text: "hello" }]);
  assert.equal(streamed.text, "hello");
});

test("a refused message comes back whole, above what was typed since", () => {
  const alone = taken("hello", { references: [{ offset: 5, ref: ticket }], attachments: [file] });
  settleFailed(alone, "m1", "wire content", refused);
  assert.equal(alone.text, "hello");
  assert.deepEqual(alone.references, [{ offset: 5, ref: ticket }]);
  assert.deepEqual(alone.attachments, [file]);

  const draft = taken("hello", { references: [{ offset: 5, ref: ticket }] });
  draft.text = "next";
  draft.references = [
    { offset: 0, ref: ticket },
    { offset: 4, ref: other },
  ];
  settleFailed(draft, "m1", "hello", refused);
  assert.equal(draft.text, "hello\nnext");
  assert.deepEqual(draft.references, [
    { offset: 5, ref: ticket },
    { offset: 10, ref: other },
  ]);
  assert.equal(draft.pending, undefined);
});

test("an uncertain message comes back once, and only it leaves when its event arrives", () => {
  const draft = taken("hello", { references: [{ offset: 5, ref: ticket }], attachments: [file] });
  draft.text = "next";
  draft.references = [{ offset: 4, ref: other }];
  settleFailed(draft, "m1", "hello", new ApiConnectionError("POST"));
  restoreSent(draft);
  assert.equal(draft.text, "hello\nnext");
  assert.equal(draft.pending.state, "unknown");
  assert.equal(acknowledgeDraft(draft, [{ type: "message", id: "m1", role: "user", text: "hello" }]), true);
  assert.equal(draft.text, "next");
  assert.deepEqual(draft.references, [{ offset: 4, ref: other }]);
  assert.deepEqual(draft.attachments, []);
});

test("a refused message of files alone comes back as files, not as the header they were sent under", () => {
  const header = "Attached file in this workspace:\n- .tendly-files/a.png";
  const draft = taken("", { attachments: [file] });
  settleFailed(draft, "m1", header, refused);
  assert.equal(draft.text, "");
  assert.deepEqual(draft.attachments, [file]);
  assert.equal(draft.pending, undefined);

  // Uncertain first, then found not to be there: the files are still files.
  const retried = taken("", { attachments: [file] });
  settleFailed(retried, "m1", header, new ApiConnectionError("POST"));
  assert.deepEqual(wordsOf(retried, "m1").item.attachments, [file]);
  assert.equal(wordsOf(retried, "m1").item.text, "");
});

test("a message sent on from the conversation has back what it names, below what is being written", () => {
  const one = { kind: "ticket", id: "t1" },
    two = { kind: "ticket", id: "t2" };
  const wire = "Attached file in this working directory:\n- /up/a.png\n\nlook at";
  const draft = {
    text: "next ",
    references: [{ offset: 5, ref: two }],
    pending: { ...pendingMessage("m1", wire, wire, session), again: true, steer: true, mentions: [one] },
  };
  settleFailed(draft, "m1", wire, new ApiConnectionError("POST"));
  const { item } = wordsOf(draft, "m1");
  assert.deepEqual(item.references, [{ offset: "look at".length, ref: one }]);
  assert.equal(putInComposer(draft, item), true);
  assert.equal(draft.text, "next \nlook at");
  assert.deepEqual(draft.references, [
    { offset: 5, ref: two },
    { offset: draft.text.length, ref: one },
  ]);
  assert.deepEqual(
    draft.attachments.map(({ path }) => path),
    ["/up/a.png"],
  );
});

test("a message sent on that does not go through has no reply to wait for", () => {
  const redirect = () => ({
    text: "next",
    redirected: [{ id: "m0" }, { id: "m1", after: 4 }],
    pending: { ...pendingMessage("m1", "hello", "hello", session), again: true },
  });
  const left = draft => draft.redirected.map(({ id }) => id);
  const turnedDown = redirect();
  settleFailed(turnedDown, "m1", "hello", refused);
  assert.deepEqual(left(turnedDown), ["m0"]);
  const lost = redirect();
  settleFailed(lost, "m1", "hello", new ApiConnectionError("POST"));
  assert.deepEqual(left(lost), ["m0", "m1"], "it may have arrived");
  step(lost, "m1", "absent");
  assert.deepEqual(left(lost), ["m0"]);
  const sent = redirect();
  settleAccepted(sent, "m1", "hello", { accepted: true, id: "m1" });
  assert.deepEqual(left(sent), ["m0", "m1"]);
});

test("a failed turn's message sent again never touches the composer", () => {
  const wire = "Attached file in this workspace:\n- .tendly-files/a.png\n\nlook";
  const again = (text = "") => ({ text, pending: { ...pendingMessage("m1", wire, wire, session), again: true } });
  const cleared = again();
  settleFailed(cleared, "m1", wire, refused);
  assert.equal(cleared.text, "", "the header it was sent under is not put in as text");
  assert.equal(cleared.pending, undefined);
  // Uncertain first, then refused when it is tried again.
  const uncertain = again();
  settleFailed(uncertain, "m1", wire, new ApiConnectionError("POST"));
  assert.equal(uncertain.text, "");
  assert.equal(uncertain.pending.state, "unknown");
  // Its words are only known as they went on the wire: the files are taken out of them.
  assert.equal(wordsOf(uncertain, "m1").item.text, "look");
  assert.deepEqual(
    wordsOf(uncertain, "m1").item.attachments.map(({ path }) => path),
    [file.path],
  );

  // What is being written stays, even when it is the same words or begins with them.
  for (const text of ["half a thought", wire, `${wire}\nand more`]) {
    const draft = again(text);
    settleAccepted(draft, "m1", wire, { accepted: true, id: "m1" });
    assert.equal(draft.text, text);
    assert.equal(draft.pending, undefined);
    const other = again(text);
    settleAccepted(other, "m1", wire, { accepted: true, id: "older" });
    acknowledgeDraft(other, [{ type: "message", id: "m1", role: "user", text: wire }]);
    assert.equal(other.text, text);
    const failed = again(text);
    settleFailed(failed, "m1", wire, refused);
    assert.equal(failed.text, text);
  }
});

const said = (id, text = "hello") => ({ type: "message", id, role: "user", text });
const states = draft => outgoingMessages(draft).map(({ id, state }) => `${id} ${state}`);

test("a sent message is shown from the moment it leaves until the conversation has it, once", () => {
  const draft = taken();
  assert.deepEqual(states(draft), ["m1 sending"]);
  settleAccepted(draft, "m1", "hello", { accepted: true, id: "m1" });
  assert.equal(draft.pending, undefined, "the next one can be sent");
  assert.deepEqual(states(draft), ["m1 accepted"]);
  assert.equal(outgoingMessages(draft)[0].note, undefined);

  const items = [{ type: "message", role: "assistant", id: "a", text: "hi" }];
  const rows = withOutgoing(items, outgoingMessages(draft), () => undefined);
  assert.deepEqual(
    rows.map(row => row.id),
    ["a", "m1"],
  );
  // Its event is there but the draft has not heard yet: still one row, the conversation's own.
  const arrived = [...items, said("m1")];
  assert.equal(
    withOutgoing(arrived, outgoingMessages(draft), () => undefined),
    arrived,
  );
  acknowledgeDraft(draft, [said("m1")]);
  assert.deepEqual(states(draft), []);
});

test("an event that comes before the receipt leaves nothing behind", () => {
  const draft = taken();
  acknowledgeDraft(draft, [said("m1")]);
  settleAccepted(draft, "m1", "hello", { accepted: true, id: "m1" });
  assert.deepEqual(states(draft), []);
  // The same when what comes back is a failure: it was sent, and nothing says otherwise.
  const lost = taken();
  acknowledgeDraft(lost, [said("m1")]);
  settleFailed(lost, "m1", "hello", new ApiConnectionError("POST"));
  assert.deepEqual(states(lost), []);
  assert.equal(lost.text, "");
  assert.equal(lost.notice, undefined);
});

test("a refused message stays beside its reason until the next one is sent", () => {
  const draft = taken();
  settleFailed(draft, "m1", "hello", refused);
  assert.deepEqual(outgoingMessages(draft), [{ id: "m1", content: "hello", state: "failed", reason: "Bad request" }]);
  assert.equal(draft.text, "hello");
  forgetFailed(draft);
  assert.deepEqual(states(draft), []);
  const closed = taken();
  refuseSent(closed, "The target is closed");
  assert.equal(closed.pending, undefined);
  assert.deepEqual(states(closed), ["m1 failed"]);
});

test("an uncertain message says it may have been sent, and is shown once through a retry", () => {
  const draft = taken();
  settleFailed(draft, "m1", "hello", new ApiError("Server error", 500));
  const [message] = outgoingMessages(draft);
  assert.equal(message.state, "unknown");
  assert.match(message.note, /may have been sent/);
  assert.equal(message.reason, "Server error");
  draft.pending.state = "sending";
  assert.deepEqual(states(draft), ["m1 sending"]);
  settleAccepted(draft, "m1", "hello", { accepted: true, id: "m1", duplicate: true });
  assert.deepEqual(states(draft), ["m1 accepted"]);
  assert.equal(draft.text, "");
});

test("messages the server holds are each shown until delivered, through a fresh read of the conversation", () => {
  const draft = taken();
  settleAccepted(draft, "m1", "hello", { accepted: true, id: "m1", delivery: "queued" });
  draft.pending = pendingMessage("m2", "more", "more", session);
  settleAccepted(draft, "m2", "more", { accepted: true, id: "m2", delivery: "parked" });
  draft.pending = pendingMessage("m3", "last", "last", session);
  settleAccepted(draft, "m3", "last", { accepted: true, id: "m3" });
  assert.deepEqual(states(draft), ["m1 accepted", "m2 accepted", "m3 accepted"]);
  assert.match(outgoingMessages(draft)[0].note, /Queued/);
  assert.equal(outgoingMessages(draft)[1].parked, true);
  // A conversation read whole has whatever was delivered: one it lacks (older than its page) is not at its end.
  acknowledgeDraft(draft, [said("m1")], true);
  assert.deepEqual(states(draft), ["m2 accepted"]);
});

test("only a turn or a client switch under way is worth waiting out", () => {
  const busy = "Wait for the active turn and its approvals before sending another message";
  assert.equal(turnStillGoing(new ApiError(busy, 409)), true);
  assert.equal(turnStillGoing(new ApiError("Wait for the client switch to finish", 409)), true);
  assert.equal(turnStillGoing(new ApiError(busy, 400)), false);
  assert.equal(turnStillGoing(new ApiError("The session configuration changed", 409)), false);
  assert.equal(turnStillGoing(new ApiConnectionError("POST")), false);
});

test("only a server without the route cannot be asked, not one without the session", () => {
  assert.equal(cannotBeAsked(new ApiError("API route not found", 404)), true);
  assert.equal(cannotBeAsked(new ApiError("Session not found", 404)), false);
  assert.equal(cannotBeAsked(new ApiError("Machine not found", 404)), false);
  assert.equal(cannotBeAsked(new ApiError("box cannot be reached", 502)), false);
  assert.equal(cannotBeAsked(new ApiConnectionError("GET")), false);
});

test("a retry the other machine is too old for leaves the message as it was, and says so until the next one", () => {
  const draft = taken();
  settleFailed(draft, "m1", "hello", new ApiConnectionError("POST"));
  assert.equal(step(draft, "m1", "outdated"), "unknown");
  assert.match(outgoingMessages(draft)[0].said.key, /older version/);
  assert.equal(wordsOf(draft, "m1").item.text, "hello");
  assert.deepEqual(uncertainMessages(draft), ["m1"]);
  assert.equal(step(draft, "m1", "retry"), "resending");
  assert.equal(outgoingMessages(draft)[0].said, undefined);
});

// The table in full. Each line is a stage, and where each thing that can happen takes it.
const HAPPENINGS = "accepted refused closed lost found absent unchecked retry letGo remove reload outdated".split(" ");
const TABLE = {
  //          accepted  refused    closed     lost      found     absent     unchecked  retry        letGo      remove     reload     outdated
  sending:
    "  arrived   returned   returned   unknown   arrived   sending    sending    sending      sending    sending    unknown    sending",
  resending:
    "arrived   unknown    unknown    unknown   arrived   resending  resending  resending    resending  resending  unknown    resending",
  unknown:
    "  unknown   unknown    unknown    unknown   arrived   returned   unknown    resending    aside      unknown    unknown    unknown",
  aside:
    "    aside     aside      aside      aside     arrived   returned   aside      aside        aside      removed    aside    aside",
  returned:
    " returned  returned   returned   returned  returned  returned   returned   returned     returned   returned   returned    returned",
  arrived:
    "  arrived   arrived    arrived    arrived   arrived   arrived    arrived    arrived      arrived    arrived    arrived    arrived",
  removed:
    "  removed   removed    removed    removed   removed   removed    removed    removed      removed    removed    removed    removed",
};
test("every stage goes where the table says for everything that can happen", () => {
  for (const [stage, line] of Object.entries(TABLE)) {
    const expected = line.trim().split(/\s+/);
    assert.equal(expected.length, HAPPENINGS.length);
    HAPPENINGS.forEach((happened, index) =>
      assert.equal(after(stage, happened), expected[index], `${stage} + ${happened}`),
    );
  }
});

/** The ways a message is held while it is out, each with its words. */
const queuedItem = { id: "m1", text: "hello", references: [{ offset: 5, ref: ticket }], attachments: [file] };
const WAYS = {
  direct: () => taken("hello", { references: [{ offset: 5, ref: ticket }], attachments: [file] }),
  queued: () => ({
    text: "",
    pending: { ...pendingMessage("m1", "hello", "hello", session), fromQueue: true, queued: queuedItem },
  }),
  steered: () => ({
    text: "",
    sent: [{ id: "m1", content: "hello", state: "sending", request: { item: queuedItem, after: 7 } }],
  }),
};
test("a message out in any way moves by the same table, and its words are there until an end", () => {
  const ENDS = ["returned", "arrived", "removed"];
  // How each stage a message can be found in is reached.
  const reach = {
    sending: [],
    resending: ["lost", "retry"],
    unknown: ["lost"],
    aside: ["lost", "letGo"],
  };
  for (const [way, make] of Object.entries(WAYS))
    for (const [stage, path] of Object.entries(reach))
      for (const happened of HAPPENINGS) {
        const draft = make(),
          name = `${way}: ${stage} + ${happened}`;
        for (const one of path) step(draft, "m1", one, { reason: "Failed" });
        assert.equal(stageOf(draft, "m1"), stage, name);
        const to = step(draft, "m1", happened, { reason: "Said" });
        assert.equal(to, after(stage, happened), name);
        assert.equal(stageOf(draft, "m1"), ENDS.includes(to) ? undefined : to, name);
        if (ENDS.includes(to)) {
          assert.equal(draft.pending, undefined, name);
          assert.deepEqual(outgoingMessages(draft), [], name);
          continue;
        }
        const { item } = wordsOf(draft, "m1");
        assert.equal(item.text, "hello", name);
        assert.deepEqual(item.references, queuedItem.references, name);
        assert.deepEqual(item.attachments, [file], name);
        assert.equal(uncertainMessages(draft).length, to === "unknown" ? 1 : 0, `${name}: what waits`);
        assert.equal(unsettledMessages(draft).length, to === "unknown" || to === "aside" ? 1 : 0, name);
        assert.equal(outgoingMessages(draft).length, 1, name);
      }
});

test("a refusal of a later try is said beside the message, and takes back nothing", () => {
  for (const [way, make] of Object.entries(WAYS)) {
    const draft = make();
    step(draft, "m1", "lost", { reason: "Gone" });
    step(draft, "m1", "retry");
    assert.equal(outgoingMessages(draft)[0].state, "sending", way);
    step(draft, "m1", "refused", { reason: "Too many requests" });
    const [row] = outgoingMessages(draft);
    assert.equal(row.state, "unknown", way);
    assert.match(row.note, /may have been sent/, way);
    assert.match(row.said.key, /last try was refused/, way);
    assert.equal(row.said.reason, "Too many requests", way);
    assert.equal(draft.text, "", `${way}: its words are not in the composer, where they would go as another message`);
    // Another try starts clean, and one that could not be checked says so in turn.
    step(draft, "m1", "retry");
    step(draft, "m1", "lost", { reason: "Gone" });
    assert.equal(outgoingMessages(draft)[0].said, undefined, way);
    step(draft, "m1", "unchecked", { reason: "Offline" });
    assert.match(outgoingMessages(draft)[0].said.key, /Could not check/, way);
  }
});

test("a send refused after one that got no answer keeps the message where it was", () => {
  const draft = taken();
  assert.equal(settleFailed(draft, "m1", "hello", new ApiConnectionError("POST")), "unknown");
  step(draft, "m1", "retry");
  assert.equal(settleFailed(draft, "m1", "hello", new ApiError("Too many requests", 429)), "unknown");
  assert.equal(draft.pending.id, "m1");
  assert.equal(draft.text, "");
  assert.equal(settleFailed(taken(), "m1", "hello", refused), "returned");
});

test("set aside, a message frees the next one, stays in its place and goes when its event comes", () => {
  const draft = WAYS.direct();
  step(draft, "m1", "lost", { reason: "Gone" });
  step(draft, "m1", "letGo", { place: "a" });
  assert.equal(draft.pending, undefined);
  assert.equal(draft.notice, undefined);
  const message = (id, role = "assistant") => ({ type: "message", role, id, text: id });
  const ids = items => withOutgoing(items, outgoingMessages(draft), () => undefined).map(row => row.id);
  draft.pending = pendingMessage("m2", "next", "next", session);
  assert.deepEqual(ids([message("a"), message("b")]), ["a", "m1", "b", "m2"]);
  assert.deepEqual(ids([message("b")]), ["m1", "b", "m2"], "its place is not read yet");
  acknowledgeDraft(draft, [said("m1")]);
  assert.deepEqual(states(draft), ["m2 sending"]);
});

test("words put back go below what the composer holds, or not at all", () => {
  const draft = { text: "half", references: [{ offset: 4, ref: other }], attachments: [{ ...file, path: "b" }] };
  assert.equal(putInComposer(draft, queuedItem), true);
  assert.equal(draft.text, "half\nhello");
  assert.deepEqual(draft.references, [
    { offset: 4, ref: other },
    { offset: 10, ref: ticket },
  ]);
  assert.deepEqual(
    draft.attachments.map(({ path }) => path),
    ["b", file.path],
  );
  const many = Array.from({ length: 40 }, (_, index) => ({ offset: 0, ref: { kind: "ticket", id: `x${index}` } }));
  const full = { text: "half" };
  assert.equal(putInComposer(full, { id: "m", text: "hello", references: many }), false);
  assert.deepEqual(full, { text: "half" });
});

test("one the server has is settled: shown on only while the server still holds it", () => {
  for (const [way, make] of Object.entries(WAYS)) {
    const draft = make();
    step(draft, "m1", "lost");
    assert.equal(settleFound(draft, "m1", undefined).content, "hello", way);
    assert.deepEqual(states(draft), [], way);
    const waits = make();
    step(waits, "m1", "lost");
    step(waits, "m1", "letGo");
    settleFound(waits, "m1", "parked");
    assert.deepEqual(states(waits), ["m1 accepted"], way);
    assert.equal(outgoingMessages(waits)[0].parked, true, way);
    assert.equal(settleFound(waits, "gone"), undefined);
  }
});

test("an answer that does not say what became of a message is none", () => {
  assert.equal(parseFound({ state: "absent" }).state, "absent");
  for (const answer of [undefined, null, "<html>", {}, { state: "maybe" }]) assert.throws(() => parseFound(answer));
});

test("a server that knows of another configuration is told from other refusals", () => {
  assert.equal(refusedAsMoved("The session configuration changed. Refresh before sending."), true);
  assert.equal(refusedAsMoved("Too many requests"), false);
});
