import { test } from "node:test";
import assert from "node:assert/strict";
import { ApiConnectionError, ApiError } from "./api.ts";
import { acknowledgeDraft, restoreSent, takeSent } from "./chat-model.ts";
import { deliveryUncertain, pendingMessage, settleAccepted, settleFailed } from "./message-delivery.ts";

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
  assert.match(draft.notice, /Delivery is uncertain/);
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
