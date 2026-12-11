import { test } from "node:test";
import assert from "node:assert/strict";
import { redo, undo } from "@codemirror/commands";
import { EditorState } from "@codemirror/state";
import {
  adjacentReference,
  composerDocument,
  composerMentions,
  deleteComposerReference,
  insertComposerReference,
  readComposer,
  referenceEditing,
} from "./composer-references.ts";
import { createChatDraftStore } from "./chat-model.ts";
import { pendingMessage, settleAccepted, settleFailed } from "./message-delivery.ts";
import { ApiError } from "./api.ts";

const requirement = { kind: "requirement", id: "r1" };
const ticket = { kind: "ticket", id: "t1" };

function editor(text, references, cursor = 0) {
  const view = {
    state: EditorState.create({
      doc: composerDocument(text, references),
      selection: { anchor: cursor },
      extensions: referenceEditing(references),
    }),
    dispatch(transaction) {
      view.state = transaction.state ?? view.state.update(transaction).state;
    },
  };
  return view;
}

test("choosing a reference replaces the # query at the caret and leaves the surrounding text for sending", () => {
  const view = editor("请看 #T1，再回复\n谢谢");
  view.dispatch(insertComposerReference(ticket, 3, 6));
  const draft = readComposer(view.state);
  assert.equal(view.state.selection.main.head, 4);
  assert.equal(draft.text, "请看 ，再回复\n谢谢");
  assert.deepEqual(draft.references, [{ offset: 3, ref: ticket }]);
  assert.deepEqual(composerMentions(draft.references), [ticket]);
});

test("Backspace removes the chip just before the caret, leaving adjacent text and other refs intact", () => {
  const view = editor(
    "先后",
    [
      { offset: 1, ref: ticket },
      { offset: 1, ref: requirement },
    ],
    2,
  );
  const from = adjacentReference(view.state, true);
  assert.equal(from, 1);
  view.dispatch(deleteComposerReference(from));
  assert.equal(view.state.selection.main.head, 1);
  const draft = readComposer(view.state);
  assert.equal(draft.text, "先后");
  assert.deepEqual(composerMentions(draft.references), [requirement]);
});

test("Delete removes the chip just after the caret and undo restores it in place", () => {
  const reference = { offset: 1, ref: ticket };
  const view = editor("ab", [reference], 1);
  const from = adjacentReference(view.state, false);
  assert.equal(from, 1);
  view.dispatch(deleteComposerReference(from));
  assert.deepEqual(composerMentions(readComposer(view.state).references), []);
  assert.equal(undo(view), true);
  assert.deepEqual(readComposer(view.state), { text: "ab", references: [reference] });
  assert.equal(redo(view), true);
  assert.deepEqual(readComposer(view.state), { text: "ab", references: [] });
});

test("replacing a selection with pasted text removes selected refs and never decodes pasted text as a ref", () => {
  const view = editor("ab", [
    { offset: 1, ref: ticket },
    { offset: 2, ref: requirement },
  ]);
  view.dispatch({ changes: { from: 1, to: 2, insert: "<b>\uFFFC</b>" }, userEvent: "input.paste" });
  const draft = readComposer(view.state);
  assert.equal(draft.text, "a<b>\uFFFC</b>b");
  assert.deepEqual(composerMentions(draft.references), [requirement]);
  assert.equal(undo(view), true);
  assert.deepEqual(composerMentions(readComposer(view.state).references), [ticket, requirement]);
});

test("drafts keep chip positions across editor remounts, and only the accepted draft clears its refs", () => {
  const store = createChatDraftStore();
  const draft = store.get("brain");
  const view = editor("abcd", [{ offset: 2, ref: requirement }], 2);
  view.dispatch({ changes: { from: 2, insert: "Z" } });
  Object.assign(draft, readComposer(view.state));
  assert.deepEqual(readComposer(editor(draft.text, draft.references).state), {
    text: "abZcd",
    references: [{ offset: 3, ref: requirement }],
  });
  const other = store.get("other");
  assert.equal(other.references, undefined);
  draft.pending = { ...pendingMessage("m1", "abZcd", draft.text, {}), mentions: composerMentions(draft.references) };
  settleFailed(draft, "m1", "abZcd", new ApiError("Refused", 400));
  assert.deepEqual(composerMentions(draft.references), [requirement]);
  draft.pending = { ...pendingMessage("queued", "queued content", "queued content", {}), fromQueue: true };
  settleAccepted(draft, "queued", "queued content", { accepted: true, id: "queued" });
  assert.deepEqual(composerMentions(draft.references), [requirement]);
  draft.pending = pendingMessage("m2", "abZcd", draft.text, {});
  settleAccepted(draft, "m2", "abZcd", { accepted: true, id: "m2" });
  assert.equal(draft.text, "");
  assert.equal(draft.references, undefined);
});
