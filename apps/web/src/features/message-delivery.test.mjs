import { test } from "node:test";
import assert from "node:assert/strict";
import { ApiConnectionError, ApiError } from "./api.ts";
import { acknowledgeDraft, restoreSent, takeSent } from "./chat-model.ts";
import {
  deliveryUncertain,
  forgetFailed,
  keepSent,
  letGo,
  outgoingMessages,
  pendingMessage,
  refuseSent,
  settleAccepted,
  settleFailed,
  turnStillGoing,
  uncertainMessages,
  withOutgoing,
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

  // Uncertain first, then refused when it is tried again.
  const retried = taken("", { attachments: [file] });
  settleFailed(retried, "m1", header, new ApiConnectionError("POST"));
  settleFailed(retried, "m1", header, refused);
  assert.equal(retried.text, "");
  assert.deepEqual(retried.attachments, [file]);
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
  settleFailed(uncertain, "m1", wire, refused);
  assert.equal(uncertain.text, "");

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

test("letting go of a message that may have been sent clears its mark and nothing else", () => {
  const draft = sending();
  takeSent(draft);
  settleFailed(draft, "m1", "hello", new ApiConnectionError("POST"));
  keepSent(draft, { id: "s1", content: "steered", state: "unknown", steer: { item: {}, after: 7 } });
  keepSent(draft, { id: "s2", content: "on its way", state: "sending" });
  assert.deepEqual(
    uncertainMessages(draft).map(({ id, after }) => [id, after]),
    [
      ["m1", undefined],
      ["s1", 7],
    ],
  );
  letGo(draft, "m1");
  assert.equal(draft.pending, undefined);
  assert.equal(draft.notice, undefined);
  assert.equal(draft.text, "hello", "the words stay in the composer");
  letGo(draft, "s1");
  assert.deepEqual(uncertainMessages(draft), []);
  assert.deepEqual(
    draft.sent.map(message => message.id),
    ["s2"],
  );
});

test("a message still on its way cannot be let go of", () => {
  const draft = sending();
  letGo(draft, "m1");
  assert.equal(draft.pending.id, "m1");
});
